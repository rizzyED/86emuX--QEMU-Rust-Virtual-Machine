//! The functions Kotlin calls (`com.emux86.app.Native`).
//!
//! Running VMs are referred to by number and looked up in a table, so a stale
//! or wrong number from Kotlin gives an error instead of touching freed memory.
use crate::config::VmConfig;
use crate::engine::Host;
use crate::error::{err, Error, Result};
use crate::session::Session;
use crate::store::Store;
use crate::{iso, memory};
use jni::objects::{JClass, JObject, JString};
use jni::sys::{jboolean, jint, jlong, jstring};
use jni::JNIEnv;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::File;
use std::mem::ManuallyDrop;
use std::os::fd::{FromRawFd, OwnedFd};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

type Sessions = Mutex<HashMap<i64, Arc<Session>>>;

fn sessions() -> &'static Sessions {
    static S: OnceLock<Sessions> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn session(handle: jlong) -> Result<Arc<Session>> {
    sessions().lock().unwrap().get(&handle).cloned().ok_or_else(|| Error("This VM isn't running.".into()))
}

/// Starting, copying and deleting take turns, so a disk is never used by two at once.
fn disk_lock() -> &'static Mutex<()> {
    static L: Mutex<()> = Mutex::new(());
    &L
}

fn ensure_stopped(id: &str) -> Result<()> {
    let busy = sessions().lock().unwrap().values().any(|s| s.vm_id == id && !s.status().phase.ended());
    if busy {
        return err("Shut this VM down first.");
    }
    Ok(())
}

/// Turns errors and panics into a Java exception; neither may cross into the JVM.
fn guard<T: Default>(env: &mut JNIEnv, f: impl FnOnce(&mut JNIEnv) -> Result<T>) -> T {
    let out = catch_unwind(AssertUnwindSafe(|| f(env))).unwrap_or_else(|_| err("Something went wrong inside 86emuX."));
    out.unwrap_or_else(|e| {
        let _ = env.throw_new("java/io/IOException", e.0);
        T::default()
    })
}

struct Text(jstring);
impl Default for Text {
    fn default() -> Self {
        Text(std::ptr::null_mut())
    }
}

fn read(env: &mut JNIEnv, s: &JString) -> Result<String> {
    Ok(env.get_string(s).map_err(|e| Error(e.to_string()))?.into())
}

fn json(env: &mut JNIEnv, v: &impl Serialize) -> Result<Text> {
    let s = env.new_string(serde_json::to_string(v)?).map_err(|e| Error(e.to_string()))?;
    Ok(Text(s.into_raw()))
}

macro_rules! export {
    ($name:ident ( $env:ident $(, $arg:ident : $ty:ty)* ) -> $ret:ty, $body:block) => {
        #[no_mangle]
        pub extern "system" fn $name<'l>(mut env: JNIEnv<'l>, _: JClass<'l> $(, $arg: $ty)*) -> $ret {
            guard(&mut env, |$env| $body).into()
        }
    };
}

impl From<Text> for jstring {
    fn from(t: Text) -> jstring {
        t.0
    }
}

fn store(env: &mut JNIEnv, base: &JString) -> Result<Store> {
    Store::open(Path::new(&read(env, base)?))
}

fn mb(v: jint) -> u32 {
    v.max(0) as u32
}

export!(Java_com_emux86_app_Native_sweep(env, base: JString<'l>) -> (), { store(env, &base)?.sweep() });

export!(Java_com_emux86_app_Native_memoryPlan(env, total: jint, avail: jint) -> jstring, {
    json(env, &memory::plan(mb(total), mb(avail)))
});

export!(Java_com_emux86_app_Native_list(env, base: JString<'l>) -> jstring, {
    let vms = store(env, &base)?.list()?;
    json(env, &vms)
});

export!(Java_com_emux86_app_Native_create(env, base: JString<'l>, cfg: JString<'l>) -> jstring, {
    let cfg: VmConfig = serde_json::from_str(&read(env, &cfg)?)?;
    let made = store(env, &base)?.create(cfg)?;
    json(env, &made)
});

export!(Java_com_emux86_app_Native_update(env, base: JString<'l>, cfg: JString<'l>) -> (), {
    let cfg: VmConfig = serde_json::from_str(&read(env, &cfg)?)?;
    let _turn = disk_lock().lock().unwrap();
    ensure_stopped(&cfg.id)?;
    store(env, &base)?.update(&cfg)
});

export!(Java_com_emux86_app_Native_duplicate(env, base: JString<'l>, id: JString<'l>, name: JString<'l>) -> jstring, {
    let (id, name) = (read(env, &id)?, read(env, &name)?);
    let _turn = disk_lock().lock().unwrap();
    ensure_stopped(&id)?;
    let made = store(env, &base)?.duplicate(&id, &name)?;
    json(env, &made)
});

export!(Java_com_emux86_app_Native_delete(env, base: JString<'l>, id: JString<'l>) -> (), {
    let id = read(env, &id)?;
    let _turn = disk_lock().lock().unwrap();
    ensure_stopped(&id)?;
    store(env, &base)?.delete(&id)
});

export!(Java_com_emux86_app_Native_inspectIso(env, fd: jint) -> jstring, {
    if fd < 0 {
        return err("The file couldn't be opened.");
    }
    // SAFETY: Kotlin keeps `fd` open for this call; ManuallyDrop leaves closing it to Kotlin.
    let file = ManuallyDrop::new(unsafe { File::from_raw_fd(fd) });
    let info = iso::inspect(&file)?;
    json(env, &info)
});

#[derive(Deserialize)]
struct Launch {
    run_dir: PathBuf,
    #[serde(flatten)]
    host: Host,
}

export!(Java_com_emux86_app_Native_start(env, base: JString<'l>, id: JString<'l>, launch: JString<'l>, iso_fd: jint) -> jlong, {
    // Taken first so it is closed on every path. SAFETY: Kotlin passes a detached fd, so we own it.
    let iso = (iso_fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(iso_fd) });
    let launch: Launch = serde_json::from_str(&read(env, &launch)?)?;
    let id = read(env, &id)?;
    let store = store(env, &base)?;
    let _turn = disk_lock().lock().unwrap();
    ensure_stopped(&id)?;
    let s = Session::start(&store, &store.get(&id)?, &launch.host, &launch.run_dir, iso)?;
    static NEXT: AtomicI64 = AtomicI64::new(1);
    let handle = NEXT.fetch_add(1, Ordering::Relaxed);
    sessions().lock().unwrap().insert(handle, Arc::new(s));
    Ok(handle)
});

export!(Java_com_emux86_app_Native_status(env, h: jlong) -> jstring, {
    let s = session(h)?.status();
    json(env, &s)
});

// Returns the picture's generation, or -1 once the VM has stopped.
export!(Java_com_emux86_app_Native_waitFrame(_env, h: jlong, seen: jlong, timeout_ms: jint) -> jlong, {
    let g = session(h)?.display().wait(seen as u64, Duration::from_millis(mb(timeout_ms).into()));
    Ok(g.map_or(-1, |g| g as i64))
});

// Width in the high 32 bits, height in the low 32.
export!(Java_com_emux86_app_Native_frameSize(_env, h: jlong) -> jlong, {
    let (w, h) = session(h)?.display().size();
    Ok((w as i64) << 32 | h as i64)
});

export!(Java_com_emux86_app_Native_key(_env, h: jlong, code: jint, down: jboolean) -> jboolean, {
    session(h)?.key(code, down != 0)
});

export!(Java_com_emux86_app_Native_typeText(env, h: jlong, text: JString<'l>) -> (), {
    let text = read(env, &text)?;
    session(h)?.type_text(&text)
});

export!(Java_com_emux86_app_Native_pointer(_env, h: jlong, x: jint, y: jint, buttons: jint) -> (), {
    session(h)?.display().pointer(x, y, buttons as u8)
});

export!(Java_com_emux86_app_Native_requestSize(_env, h: jlong, w: jint, height: jint) -> jboolean, {
    let side = |v: jint| v.clamp(320, 4096) as u16;
    session(h)?.display().request_size(side(w) & !7, side(height) & !1)
});

export!(Java_com_emux86_app_Native_powerButton(_env, h: jlong) -> (), { session(h)?.power_button() });
export!(Java_com_emux86_app_Native_reset(_env, h: jlong) -> (), { session(h)?.reset() });
export!(Java_com_emux86_app_Native_setPaused(_env, h: jlong, paused: jboolean) -> (), { session(h)?.set_paused(paused != 0) });
export!(Java_com_emux86_app_Native_kill(_env, h: jlong) -> (), { session(h)?.kill(); Ok(()) });

export!(Java_com_emux86_app_Native_balanceMemory(_env, h: jlong, avail: jint, threshold: jint) -> (), {
    session(h)?.balance_memory(mb(avail), mb(threshold))
});

export!(Java_com_emux86_app_Native_release(_env, h: jlong) -> (), {
    let gone = sessions().lock().unwrap().remove(&h);
    drop(gone);
    Ok(())
});

// Draws the current picture on an Android Surface. False if there is nothing to draw on.
export!(Java_com_emux86_app_Native_render(env, h: jlong, surface: JObject<'l>) -> jboolean, {
    let s = session(h)?;
    window::draw(env, &surface, &s)
});

#[cfg(target_os = "android")]
mod window {
    use super::*;
    use std::ffi::c_void;

    #[repr(C)]
    struct Buffer {
        width: i32,
        height: i32,
        stride: i32,
        format: i32,
        bits: *mut c_void,
        reserved: [u32; 6],
    }

    #[link(name = "android")]
    extern "C" {
        fn ANativeWindow_fromSurface(env: *mut jni::sys::JNIEnv, surface: jni::sys::jobject) -> *mut c_void;
        fn ANativeWindow_setBuffersGeometry(win: *mut c_void, w: i32, h: i32, format: i32) -> i32;
        fn ANativeWindow_lock(win: *mut c_void, out: *mut Buffer, dirty: *mut c_void) -> i32;
        fn ANativeWindow_unlockAndPost(win: *mut c_void) -> i32;
        fn ANativeWindow_release(win: *mut c_void);
    }

    const RGBX_8888: i32 = 2;

    pub fn draw(env: &mut JNIEnv, surface: &JObject, s: &Session) -> Result<bool> {
        let (w, h) = s.display().size();
        // SAFETY: the window is checked for null and released once; the buffer is
        // only used between a successful lock and unlock, within the size it reports.
        unsafe {
            let win = ANativeWindow_fromSurface(env.get_raw(), surface.as_raw());
            if win.is_null() {
                return Ok(false);
            }
            // Buffers stay guest-sized; the phone's display hardware does the scaling.
            ANativeWindow_setBuffersGeometry(win, w as i32, h as i32, RGBX_8888);
            let mut buf: Buffer = std::mem::zeroed();
            let mut drawn = false;
            if ANativeWindow_lock(win, &mut buf, std::ptr::null_mut()) == 0 {
                if buf.format == RGBX_8888 && !buf.bits.is_null() && buf.stride >= buf.width && buf.width > 0 && buf.height > 0 {
                    let (bw, bh, stride) = (buf.width as usize, buf.height as usize, buf.stride as usize);
                    let px = std::slice::from_raw_parts_mut(buf.bits.cast::<u32>(), stride * bh);
                    drawn = s.display().draw(px, bw, bh, stride);
                    if !drawn {
                        px.fill(0xff00_0000);
                    }
                }
                ANativeWindow_unlockAndPost(win);
            }
            ANativeWindow_release(win);
            Ok(drawn)
        }
    }
}

#[cfg(not(target_os = "android"))]
mod window {
    use super::*;
    pub fn draw(_: &mut JNIEnv, _: &JObject, _: &Session) -> Result<bool> {
        Ok(false)
    }
}
