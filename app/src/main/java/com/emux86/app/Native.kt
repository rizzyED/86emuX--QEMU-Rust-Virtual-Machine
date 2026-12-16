package com.emux86.app

/** The Rust core (`core/src/jni_bridge.rs`). Every call can throw [java.io.IOException] with a message for the user. */
object Native {
    init {
        System.loadLibrary("emux_core")
    }

    @JvmStatic external fun sweep(base: String)
    @JvmStatic external fun memoryPlan(totalMb: Int, availMb: Int): String
    @JvmStatic external fun list(base: String): String
    @JvmStatic external fun create(base: String, config: String): String
    @JvmStatic external fun update(base: String, config: String)
    @JvmStatic external fun duplicate(base: String, id: String, name: String): String
    @JvmStatic external fun delete(base: String, id: String)

    /** Leaves [fd] open. */
    @JvmStatic external fun inspectIso(fd: Int): String

    /** Takes ownership of [isoFd], or -1 for no disc. Blocks until the engine is up. */
    @JvmStatic external fun start(base: String, id: String, launch: String, isoFd: Int): Long
    @JvmStatic external fun status(vm: Long): String
    @JvmStatic external fun waitFrame(vm: Long, seen: Long, timeoutMs: Int): Long
    @JvmStatic external fun frameSize(vm: Long): Long
    @JvmStatic external fun render(vm: Long, surface: Any): Boolean
    @JvmStatic external fun requestSize(vm: Long, width: Int, height: Int): Boolean
    @JvmStatic external fun key(vm: Long, androidKey: Int, down: Boolean): Boolean
    @JvmStatic external fun typeText(vm: Long, text: String)
    @JvmStatic external fun pointer(vm: Long, x: Int, y: Int, buttons: Int)
    @JvmStatic external fun powerButton(vm: Long)
    @JvmStatic external fun reset(vm: Long)
    @JvmStatic external fun setPaused(vm: Long, paused: Boolean)
    @JvmStatic external fun kill(vm: Long)
    @JvmStatic external fun balanceMemory(vm: Long, availMb: Int, thresholdMb: Int)
    @JvmStatic external fun release(vm: Long)
}
