package com.emux86.app

import android.app.ActivityManager
import android.content.Context
import android.net.ConnectivityManager
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.net.Inet4Address

data class Vm(
    val id: String = "",
    val name: String = "",
    val guest: String = "linux",
    val firmware: String = "bios",
    val autoRam: Boolean = true,
    val ramMb: Int = 1024,
    val cpus: Int = 2,
    val diskGb: Int = 16,
    val network: Boolean = false,
    val isoFirst: Boolean = false,
    val isoUri: String? = null,
    val isoName: String? = null,
) {
    fun toJson(): String = JSONObject()
        .put("id", id).put("name", name).put("guest", guest).put("firmware", firmware)
        .put("auto_ram", autoRam).put("ram_mb", ramMb).put("cpus", cpus).put("disk_gb", diskGb)
        .put("network", network).put("iso_first", isoFirst)
        .put("iso_uri", isoUri ?: JSONObject.NULL).put("iso_name", isoName ?: JSONObject.NULL)
        .toString()

    companion object {
        fun from(o: JSONObject) = Vm(
            o.getString("id"), o.getString("name"), o.getString("guest"), o.getString("firmware"),
            o.getBoolean("auto_ram"), o.getInt("ram_mb"), o.getInt("cpus"), o.getInt("disk_gb"),
            o.getBoolean("network"), o.getBoolean("iso_first"),
            o.text("iso_uri"), o.text("iso_name"),
        )

        private fun JSONObject.text(key: String) = if (isNull(key)) null else getString(key)
    }
}

class MemoryPlan(val recommendedMb: Int, val maxMb: Int)

/** Storage and device facts. Calls touch the disk, so use a background thread. */
class Vms(private val context: Context) {
    private val base = context.filesDir.path

    fun list(): List<Vm> = JSONArray(Native.list(base)).let { a -> List(a.length()) { Vm.from(a.getJSONObject(it)) } }
    fun get(id: String): Vm? = list().find { it.id == id }
    fun save(vm: Vm) = if (vm.id.isEmpty()) Native.create(base, vm.toJson()) else Native.update(base, vm.toJson())
    fun duplicate(vm: Vm) = Native.duplicate(base, vm.id, "${vm.name.take(50)} copy")
    fun delete(vm: Vm) = Native.delete(base, vm.id)
    fun sweep() = Native.sweep(base)

    fun memoryPlan(): MemoryPlan {
        val m = memory()
        val o = JSONObject(Native.memoryPlan(m.total, m.available))
        return MemoryPlan(o.getInt("recommended_mb"), o.getInt("max_mb"))
    }

    class Memory(val total: Int, val available: Int, val threshold: Int)

    fun memory(): Memory {
        val info = ActivityManager.MemoryInfo()
        context.getSystemService(ActivityManager::class.java).getMemoryInfo(info)
        fun mb(bytes: Long) = (bytes shr 20).toInt()
        return Memory(mb(info.totalMem), mb(info.availMem), mb(info.threshold))
    }

    fun freeDiskGb(): Int = (context.filesDir.usableSpace shr 30).toInt()

    /** Starts a VM and returns its number for [Native]. Blocks. */
    fun start(vm: Vm, width: Int, height: Int): Long {
        val libs = context.applicationInfo.nativeLibraryDir
        val m = memory()
        val launch = JSONObject()
            .put("run_dir", context.cacheDir.path)
            .put("qemu", "$libs/libqemu.so").put("lib_dir", libs)
            .put("firmware", firmware().path)
            .put("total_mb", m.total).put("avail_mb", m.available)
            .put("width", width).put("height", height)
            .put("dns", dnsServer() ?: JSONObject.NULL)
        return Native.start(base, vm.id, launch.toString(), vm.isoUri?.let(::openIso) ?: -1)
    }

    private fun openIso(uri: String): Int = try {
        context.contentResolver.openFileDescriptor(android.net.Uri.parse(uri), "r")!!.detachFd()
    } catch (e: Exception) {
        throw java.io.IOException("The ISO file was moved or deleted. Edit the VM to pick it again, or remove it.")
    }

    private fun dnsServer(): String? {
        val net = context.getSystemService(ConnectivityManager::class.java)
        val servers = net.getLinkProperties(net.activeNetwork)?.dnsServers ?: return null
        return servers.firstOrNull { it is Inet4Address }?.hostAddress
    }

    /** Unpacks BIOS/UEFI files from the APK, again after each app update. */
    private fun firmware(): File {
        val info = context.packageManager.getPackageInfo(context.packageName, 0)
        val dir = File(context.filesDir, "firmware-${info.lastUpdateTime}")
        if (dir.isDirectory) return dir
        context.filesDir.listFiles { f -> f.name.startsWith("firmware-") }?.forEach { it.deleteRecursively() }
        val tmp = File(context.filesDir, "firmware-tmp").apply { mkdirs() }
        for (name in context.assets.list("firmware").orEmpty()) {
            context.assets.open("firmware/$name").use { from -> File(tmp, name).outputStream().use { from.copyTo(it) } }
        }
        check(tmp.renameTo(dir)) { "Couldn't unpack the firmware." }
        return dir
    }
}
