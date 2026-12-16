package com.emux86.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import org.json.JSONObject

/** The one VM that can run at a time. Main thread only. */
object Running {
    sealed class State
    object Off : State()
    class Starting(val id: String) : State()
    class On(val id: String, val vm: Long) : State()

    /** [problem] is null after a normal shutdown. */
    class Ended(val id: String, val problem: String?) : State()

    var state: State = Off
        set(value) {
            field = value
            listeners.toList().forEach { it() }
        }
    val listeners = mutableSetOf<() -> Unit>()

    val vmId: String?
        get() = when (val s = state) {
            is Starting -> s.id
            is On -> s.id
            else -> null
        }
}

/** Keeps the VM alive while other apps are in front, and manages its memory. */
class VmService : Service() {
    companion object {
        private const val CHANNEL = "running"
        private const val POLL_MS = 3000L

        fun start(c: Context, id: String, name: String, width: Int, height: Int) {
            Running.state = Running.Starting(id)
            c.startForegroundService(
                Intent(c, VmService::class.java).putExtra("id", id).putExtra("name", name)
                    .putExtra("width", width).putExtra("height", height)
            )
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val id = intent?.getStringExtra("id")
        val name = intent?.getStringExtra("name").orEmpty()
        val note = notification(id, name)
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(1, note, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        } else {
            startForeground(1, note)
        }
        if (intent == null || id == null) {
            stopSelf()
            return START_NOT_STICKY
        }
        val (w, h) = intent.getIntExtra("width", 1280) to intent.getIntExtra("height", 720)
        Thread({ run(id, w, h) }, "vm-$id").start()
        return START_NOT_STICKY
    }

    private fun run(id: String, width: Int, height: Int) {
        var vm = 0L
        val problem = try {
            val vms = Vms(this)
            vm = vms.start(vms.get(id) ?: error("This VM no longer exists."), width, height)
            val on = Running.On(id, vm)
            mainThread.post { Running.state = on }
            supervise(vms, vm)
        } catch (e: Exception) {
            e.message ?: "The VM couldn't start."
        }
        mainThread.post {
            Running.state = Running.Ended(id, problem)
            if (vm != 0L) Thread { Native.release(vm) }.start()
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf()
        }
    }

    /** Returns once the VM has stopped, with a message if that wasn't intended. */
    private fun supervise(vms: Vms, vm: Long): String? {
        var sinceCheck = POLL_MS
        while (true) {
            val status = JSONObject(Native.status(vm))
            when (status.getString("phase")) {
                "powered_off", "killed" -> return null
                "crashed" -> return "The VM stopped unexpectedly.\n\n${status.optString("detail")}".trim()
            }
            if (sinceCheck >= POLL_MS) {
                sinceCheck = 0
                val m = vms.memory()
                // A guest without the memory driver just ignores this.
                runCatching { Native.balanceMemory(vm, m.available, m.threshold) }
            }
            Thread.sleep(250)
            sinceCheck += 250
        }
    }

    private fun notification(id: String?, name: String): Notification {
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel(CHANNEL, "Running VM", NotificationManager.IMPORTANCE_LOW))
        val open = Intent(this, VmActivity::class.java).putExtra(VmActivity.ID, id).putExtra(VmActivity.NAME, name)
        val tap = PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_notify)
            .setContentTitle("$name is running")
            .setContentText("Tap to open it")
            .setContentIntent(tap)
            .setOngoing(true)
            .build()
    }
}
