//! Display and input link to the engine (RFB/VNC over a private socket).
//!
//! The engine is treated as untrusted: every size and rectangle is checked
//! before it touches memory.
use crate::error::{err, Result};
use std::io::{BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const MAX_SIDE: usize = 8192;
const MAX_PIXELS: usize = 7680 * 4320;
const MAX_CURSOR: usize = 512;

const RAW: i32 = 0;
const COPY_RECT: i32 = 1;
const DESKTOP_SIZE: i32 = -223;
const RICH_CURSOR: i32 = -239;
const QEMU_KEYS: i32 = -258;
const EXT_DESKTOP_SIZE: i32 = -308;
const ALPHA_CURSOR: i32 = -314;

#[derive(Default)]
struct Cursor {
    w: usize,
    h: usize,
    hot_x: i32,
    hot_y: i32,
    /// Premultiplied 0xAABBGGRR.
    pixels: Vec<u32>,
}

#[derive(Default)]
struct Screen {
    w: usize,
    h: usize,
    /// 0xXXBBGGRR, which is RGBX byte order, what Android windows expect.
    pixels: Vec<u32>,
    cursor: Cursor,
    pointer: (i32, i32),
    generation: u64,
    can_resize: bool,
    closed: bool,
}

#[derive(Default)]
struct Shared {
    screen: Mutex<Screen>,
    changed: Condvar,
}

pub struct Display {
    shared: Arc<Shared>,
    out: Arc<Mutex<UnixStream>>,
}

impl Display {
    pub fn connect(stream: UnixStream) -> Result<Self> {
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        let mut input = BufReader::with_capacity(1 << 18, stream.try_clone()?);
        let mut out = stream;
        let (w, h) = handshake(&mut input, &mut out)?;
        out.set_read_timeout(None)?;
        let shared = Arc::new(Shared::default());
        shared.screen.lock().unwrap().resize(w, h)?;
        let out = Arc::new(Mutex::new(out));
        let d = Display { shared: shared.clone(), out: out.clone() };
        d.send(&update_request(false, w, h))?;
        std::thread::Builder::new().name("display".into()).spawn(move || {
            let _ = read_loop(&mut input, &shared, &out);
            shared.screen.lock().unwrap().closed = true;
            shared.changed.notify_all();
        })?;
        Ok(d)
    }

    fn send(&self, msg: &[u8]) -> Result<()> {
        Ok(self.out.lock().unwrap().write_all(msg)?)
    }

    /// Waits until the picture differs from generation `seen`. Returns the
    /// current generation, or `None` once the engine is gone.
    pub fn wait(&self, seen: u64, timeout: Duration) -> Option<u64> {
        let s = self.shared.screen.lock().unwrap();
        let (s, _) = self.shared.changed.wait_timeout_while(s, timeout, |s| !s.closed && s.generation == seen).unwrap();
        (!s.closed).then_some(s.generation)
    }

    pub fn size(&self) -> (usize, usize) {
        let s = self.shared.screen.lock().unwrap();
        (s.w, s.h)
    }

    /// Draws the screen and mouse pointer into `dst`, whose rows are `stride`
    /// pixels apart. Draws nothing and returns false if the sizes don't match.
    pub fn draw(&self, dst: &mut [u32], w: usize, h: usize, stride: usize) -> bool {
        let s = self.shared.screen.lock().unwrap();
        if (w, h) != (s.w, s.h) || stride < w || h.checked_mul(stride).is_none_or(|n| dst.len() < n) {
            return false;
        }
        for (to, from) in dst.chunks_exact_mut(stride).zip(s.pixels.chunks_exact(w)) {
            to[..w].copy_from_slice(from);
        }
        let c = &s.cursor;
        for cy in 0..c.h {
            for cx in 0..c.w {
                let x = s.pointer.0 - c.hot_x + cx as i32;
                let y = s.pointer.1 - c.hot_y + cy as i32;
                if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
                    let p = &mut dst[y as usize * stride + x as usize];
                    *p = blend(c.pixels[cy * c.w + cx], *p);
                }
            }
        }
        true
    }

    /// `buttons`: 1 left, 2 middle, 4 right, 8 wheel up, 16 wheel down.
    pub fn pointer(&self, x: i32, y: i32, buttons: u8) -> Result<()> {
        let (x, y) = {
            let mut s = self.shared.screen.lock().unwrap();
            let p = (x.clamp(0, s.w as i32 - 1), y.clamp(0, s.h as i32 - 1));
            if p != s.pointer {
                s.pointer = p;
                s.generation += 1;
            }
            p
        };
        self.shared.changed.notify_all();
        let mut m = vec![5, buttons];
        m.extend((x as u16).to_be_bytes());
        m.extend((y as u16).to_be_bytes());
        self.send(&m)
    }

    pub fn key(&self, scancode: u32, down: bool) -> Result<()> {
        let mut m = vec![255, 0];
        m.extend(u16::from(down).to_be_bytes());
        m.extend(0u32.to_be_bytes());
        m.extend(scancode.to_be_bytes());
        self.send(&m)
    }

    /// Asks the guest to change resolution. Returns false if it can't.
    pub fn request_size(&self, w: u16, h: u16) -> Result<bool> {
        if !self.shared.screen.lock().unwrap().can_resize {
            return Ok(false);
        }
        let mut m = vec![251, 0];
        m.extend(w.to_be_bytes());
        m.extend(h.to_be_bytes());
        m.extend([1, 0]);
        m.extend([0; 8]); // screen id, x, y
        m.extend(w.to_be_bytes());
        m.extend(h.to_be_bytes());
        m.extend([0; 4]);
        self.send(&m)?;
        Ok(true)
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        if let Ok(s) = self.out.lock() {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// `src` is premultiplied.
fn blend(src: u32, dst: u32) -> u32 {
    let inv = 255 - (src >> 24);
    let ch = |shift: u32| {
        let v = ((src >> shift) & 255) + ((dst >> shift) & 255) * inv / 255;
        v.min(255) << shift
    };
    0xff00_0000 | ch(0) | ch(8) | ch(16)
}

impl Screen {
    fn resize(&mut self, w: usize, h: usize) -> Result<()> {
        if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || w * h > MAX_PIXELS {
            return err("The engine reported an impossible screen size.");
        }
        if (w, h) != (self.w, self.h) {
            (self.w, self.h) = (w, h);
            self.pixels = vec![0xff00_0000; w * h];
            self.pointer = (self.pointer.0.min(w as i32 - 1), self.pointer.1.min(h as i32 - 1));
        }
        Ok(())
    }

    fn check(&self, x: usize, y: usize, w: usize, h: usize) -> Result<()> {
        if x + w > self.w || y + h > self.h {
            return err("The engine sent a picture outside the screen.");
        }
        Ok(())
    }

    fn copy_rect(&mut self, sx: usize, sy: usize, x: usize, y: usize, w: usize, h: usize) -> Result<()> {
        self.check(x, y, w, h)?;
        self.check(sx, sy, w, h)?;
        let mut row = |i: usize| {
            let from = (sy + i) * self.w + sx;
            self.pixels.copy_within(from..from + w, (y + i) * self.w + x);
        };
        if sy < y {
            (0..h).rev().for_each(&mut row);
        } else {
            (0..h).for_each(&mut row);
        }
        Ok(())
    }
}

fn array<const N: usize>(r: &mut impl Read) -> Result<[u8; N]> {
    let mut b = [0; N];
    r.read_exact(&mut b)?;
    Ok(b)
}

fn bytes(r: &mut impl Read, n: usize) -> Result<Vec<u8>> {
    let mut b = vec![0; n];
    r.read_exact(&mut b)?;
    Ok(b)
}

fn skip(r: &mut impl Read, n: u32) -> Result<()> {
    std::io::copy(&mut r.take(n.into()), &mut std::io::sink())?;
    Ok(())
}

fn be16(b: &[u8]) -> usize {
    usize::from(u16::from_be_bytes([b[0], b[1]]))
}

fn update_request(incremental: bool, w: usize, h: usize) -> Vec<u8> {
    let mut m = vec![3, incremental.into(), 0, 0, 0, 0];
    m.extend((w as u16).to_be_bytes());
    m.extend((h as u16).to_be_bytes());
    m
}

fn handshake(input: &mut impl Read, out: &mut impl Write) -> Result<(usize, usize)> {
    if array::<12>(input)? != *b"RFB 003.008\n" {
        return err("Unexpected display protocol.");
    }
    out.write_all(b"RFB 003.008\n")?;
    let [n] = array(input)?;
    // Type 1 = none; the socket sits in app-private storage.
    if !bytes(input, n.into())?.contains(&1) {
        return err("The engine refused the display connection.");
    }
    out.write_all(&[1])?;
    if array::<4>(input)? != [0; 4] {
        return err("The engine refused the display connection.");
    }
    out.write_all(&[1])?;
    let init: [u8; 24] = array(input)?;
    skip(input, u32::from_be_bytes([init[20], init[21], init[22], init[23]]))?;

    // 32-bit little-endian pixels with red in the low byte.
    let mut m = vec![0, 0, 0, 0, 32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 0, 8, 16, 0, 0, 0];
    let encodings = [COPY_RECT, RAW, EXT_DESKTOP_SIZE, DESKTOP_SIZE, ALPHA_CURSOR, RICH_CURSOR, QEMU_KEYS];
    m.extend([2, 0]);
    m.extend((encodings.len() as u16).to_be_bytes());
    encodings.iter().for_each(|e| m.extend(e.to_be_bytes()));
    out.write_all(&m)?;
    Ok((be16(&init[0..]), be16(&init[2..])))
}

fn read_loop(input: &mut impl Read, shared: &Shared, out: &Mutex<UnixStream>) -> Result<()> {
    loop {
        match array::<1>(input)?[0] {
            0 => {
                let [_, a, b] = array(input)?;
                let before = shared.screen.lock().unwrap().size();
                for _ in 0..be16(&[a, b]) {
                    rectangle(input, shared)?;
                }
                let (w, h) = {
                    let mut s = shared.screen.lock().unwrap();
                    s.generation += 1;
                    s.size()
                };
                shared.changed.notify_all();
                let full = (w, h) != before;
                out.lock().unwrap().write_all(&update_request(!full, w, h))?;
            }
            1 => {
                let h: [u8; 5] = array(input)?;
                skip(input, be16(&h[3..]) as u32 * 6)?;
            }
            2 => {} // bell
            3 => {
                let h: [u8; 7] = array(input)?;
                skip(input, u32::from_be_bytes([h[3], h[4], h[5], h[6]]))?;
            }
            _ => return err("Unknown display message."),
        }
    }
}

impl Screen {
    fn size(&self) -> (usize, usize) {
        (self.w, self.h)
    }
}

fn rectangle(input: &mut impl Read, shared: &Shared) -> Result<()> {
    let h: [u8; 12] = array(input)?;
    let (x, y, w, hgt) = (be16(&h[0..]), be16(&h[2..]), be16(&h[4..]), be16(&h[6..]));
    let lock = || shared.screen.lock().unwrap();
    match i32::from_be_bytes([h[8], h[9], h[10], h[11]]) {
        RAW => {
            lock().check(x, y, w, hgt)?;
            // Only this thread resizes the screen, so the check stays valid
            // while rows are read without holding the lock.
            let mut row = vec![0u8; w * 4];
            for r in 0..hgt {
                input.read_exact(&mut row)?;
                let mut s = lock();
                let at = (y + r) * s.w + x;
                for (p, c) in s.pixels[at..at + w].iter_mut().zip(row.chunks_exact(4)) {
                    *p = u32::from_le_bytes([c[0], c[1], c[2], 0xff]);
                }
            }
        }
        COPY_RECT => {
            let b: [u8; 4] = array(input)?;
            lock().copy_rect(be16(&b[0..]), be16(&b[2..]), x, y, w, hgt)?;
        }
        DESKTOP_SIZE => lock().resize(w, hgt)?,
        EXT_DESKTOP_SIZE => {
            let [n, ..] = array::<4>(input)?;
            skip(input, u32::from(n) * 16)?;
            let mut s = lock();
            s.can_resize = true;
            // y is a status; non-zero means our own request was refused.
            if y == 0 {
                s.resize(w, hgt)?;
            }
        }
        RICH_CURSOR => {
            cursor_size(w, hgt)?;
            let px = bytes(input, w * hgt * 4)?;
            let stride = w.div_ceil(8);
            let mask = bytes(input, stride * hgt)?;
            let visible = |i: usize| mask[i / w * stride + i % w / 8] & (0x80 >> (i % w % 8)) != 0;
            let pixels = px
                .chunks_exact(4)
                .enumerate()
                .map(|(i, c)| if visible(i) { u32::from_le_bytes([c[0], c[1], c[2], 0xff]) } else { 0 })
                .collect();
            set_cursor(&mut lock(), x, y, w, hgt, pixels);
        }
        ALPHA_CURSOR => {
            cursor_size(w, hgt)?;
            if array::<4>(input)? != [0; 4] {
                return err("Unsupported pointer format.");
            }
            // QEMU sends its internal BGRA layout here.
            let px = bytes(input, w * hgt * 4)?;
            let pixels = px.chunks_exact(4).map(|c| u32::from_le_bytes([c[2], c[1], c[0], c[3]])).collect();
            set_cursor(&mut lock(), x, y, w, hgt, pixels);
        }
        QEMU_KEYS => {}
        _ => return err("Unknown picture format."),
    }
    Ok(())
}

fn cursor_size(w: usize, h: usize) -> Result<()> {
    if w > MAX_CURSOR || h > MAX_CURSOR {
        return err("The engine sent an oversized mouse pointer.");
    }
    Ok(())
}

fn set_cursor(s: &mut Screen, hot_x: usize, hot_y: usize, w: usize, h: usize, pixels: Vec<u32>) {
    s.cursor = Cursor { w, h, hot_x: hot_x as i32, hot_y: hot_y as i32, pixels };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared(w: usize, h: usize) -> Shared {
        let s = Shared::default();
        s.screen.lock().unwrap().resize(w, h).unwrap();
        s
    }

    fn rect(x: u16, y: u16, w: u16, h: u16, enc: i32, body: &[u8]) -> Vec<u8> {
        let mut m: Vec<u8> = [x, y, w, h].iter().flat_map(|v| v.to_be_bytes()).collect();
        m.extend(enc.to_be_bytes());
        m.extend(body);
        m
    }

    #[test]
    fn hostile_rectangles_are_refused() {
        let s = shared(4, 4);
        for m in [
            rect(3, 0, 2, 1, RAW, &[0; 8]),
            rect(0, 0, 4, 5, RAW, &[0; 80]),
            rect(0, 0, 2, 2, COPY_RECT, &[0, 3, 0, 3]),
            rect(0, 0, 65535, 65535, DESKTOP_SIZE, &[]),
            rect(0, 0, 0, 0, DESKTOP_SIZE, &[]),
            rect(0, 0, 65535, 65535, ALPHA_CURSOR, &[0; 4]),
            rect(0, 0, 1, 1, 777, &[]),
        ] {
            assert!(rectangle(&mut m.as_slice(), &s).is_err(), "{m:?}");
        }
        assert_eq!(s.screen.lock().unwrap().size(), (4, 4));
    }

    #[test]
    fn random_garbage_never_panics() {
        let mut x = 0x2545_f491u32;
        for _ in 0..20_000 {
            let s = shared(16, 16);
            let junk: Vec<u8> = (0..64)
                .map(|i| {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    // Bias towards small sizes and known encodings so parsing gets deep.
                    if i % 12 < 8 { (x % 18) as u8 * (i % 2) as u8 } else { [0, 0, 0, (x % 2) as u8][i % 12 - 8] }
                })
                .collect();
            let mut r = junk.as_slice();
            while rectangle(&mut r, &s).is_ok() && !r.is_empty() {}
        }
    }

    #[test]
    fn overlapping_copy_is_correct() {
        let s = shared(1, 4);
        let mut s = s.screen.lock().unwrap();
        s.pixels = vec![1, 2, 3, 4];
        s.copy_rect(0, 0, 0, 1, 1, 3).unwrap();
        assert_eq!(s.pixels, [1, 1, 2, 3]);
        s.copy_rect(0, 1, 0, 0, 1, 3).unwrap();
        assert_eq!(s.pixels, [1, 2, 3, 3]);
    }

    #[test]
    fn blending() {
        assert_eq!(blend(0, 0xff11_2233), 0xff11_2233);
        assert_eq!(blend(0xffaa_bbcc, 0xff11_2233), 0xffaa_bbcc);
    }
}
