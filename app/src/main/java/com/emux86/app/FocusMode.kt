package com.emux86.app

import android.app.Activity
import android.app.ActivityManager
import android.app.admin.DeviceAdminReceiver
import android.app.admin.DevicePolicyManager
import android.content.ComponentName

class AdminReceiver : DeviceAdminReceiver()

/**
 * Keeps the phone inside the VM until the VM is off.
 *
 * On an ordinary phone this is Android's app pinning, which the user can still
 * leave with the system gesture; we pin again when they return. If 86emuX is the
 * device owner, Home, Recents and notifications are blocked completely.
 */
class FocusMode(private val activity: Activity) {
    var on = false
        private set

    private val policy = activity.getSystemService(DevicePolicyManager::class.java)
    private val activities = activity.getSystemService(ActivityManager::class.java)

    val strict: Boolean get() = policy.isDeviceOwnerApp(activity.packageName)

    fun enter() {
        on = true
        if (strict) {
            val admin = ComponentName(activity, AdminReceiver::class.java)
            policy.setLockTaskPackages(admin, arrayOf(activity.packageName))
            policy.setLockTaskFeatures(admin, DevicePolicyManager.LOCK_TASK_FEATURE_NONE)
        }
        pin()
    }

    /** Call from onResume: pins again if the user slipped out. */
    fun resume() {
        if (on) pin()
    }

    fun leave() {
        if (!on) return
        on = false
        if (activities.lockTaskModeState != ActivityManager.LOCK_TASK_MODE_NONE) {
            runCatching { activity.stopLockTask() }
        }
    }

    private fun pin() {
        if (activities.lockTaskModeState == ActivityManager.LOCK_TASK_MODE_NONE) {
            runCatching { activity.startLockTask() }
        }
    }
}
