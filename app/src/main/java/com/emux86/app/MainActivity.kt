package com.emux86.app

import android.Manifest
import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.LinearLayout
import android.widget.PopupMenu
import android.widget.ProgressBar
import android.widget.ScrollView

/** The list of virtual machines. */
class MainActivity : Activity() {
    private lateinit var vms: Vms
    private lateinit var list: LinearLayout
    private val refresh = { reload() }

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        vms = Vms(this)
        list = column(this)
        val scroll = ScrollView(this).apply {
            clipToPadding = false
            setPadding(dp(20), dp(8), dp(20), dp(24))
            addView(list)
        }
        val add = button(this, "New virtual machine", Look.FILLED) { startActivity(Intent(this, EditActivity::class.java)) }
        val root = column(this, label(this, "86emuX", 30f, bold = true).margins(20, 20, 20, 8), scroll, add.margins(20, 8, 20, 16))
        (scroll.layoutParams as LinearLayout.LayoutParams).apply { height = 0; weight = 1f }
        showInset(root)

        if (state == null) {
            if (Running.state is Running.Off) load({}, { vms.sweep() }) {}
            if (Build.VERSION.SDK_INT >= 33) requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
        }
    }

    override fun onStart() {
        super.onStart()
        Running.listeners += refresh
        reload()
    }

    override fun onStop() {
        Running.listeners -= refresh
        super.onStop()
    }

    private fun reload() = load({ alert(it) }, { vms.list() }) { all ->
        list.removeAllViews()
        if (all.isEmpty()) {
            list.addView(label(this, "No virtual machines yet", 18f, bold = true).margins(top = 48))
            val hint = "Create one, pick an x86 ISO file from this phone, and start it. Lightweight Linux such as Alpine runs best."
            list.addView(label(this, hint, 15f, R.color.muted).margins(top = 8))
        }
        all.forEach { list.addView(card(it), LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(12) }) }
    }

    private fun card(vm: Vm): View {
        val active = Running.vmId == vm.id
        val memory = if (vm.autoRam) "automatic memory" else "${vm.ramMb} MB memory"
        val cores = if (vm.cpus == 1) "1 core" else "${vm.cpus} cores"
        val details = "${guestName(vm.guest)}, $cores, $memory, ${vm.diskGb} GB disk"
        val text = column(
            this,
            label(this, vm.name, 18f, bold = true),
            label(this, if (active) "Running" else details, 14f, if (active) R.color.accent else R.color.muted).margins(top = 2),
            label(this, vm.isoName ?: "No disc", 14f, R.color.muted).margins(top = 2),
        )
        val open = button(this, if (active) "Open" else "Start", Look.FILLED) { open(vm) }
        val more = button(this, "More", Look.QUIET) { menu(it, vm) }
        val actions = row(this, open, more).apply { gravity = Gravity.START }
        (more.layoutParams as LinearLayout.LayoutParams).leftMargin = dp(8)
        return column(this, text, actions.margins(top = 12)).apply {
            background = rounded(context, R.color.surface, 20)
            setPadding(dp(20), dp(16), dp(20), dp(16))
        }
    }

    private fun open(vm: Vm) {
        val other = Running.vmId
        if (other != null && other != vm.id) return alert("Shut down the VM that's running before you start another one.")
        startActivity(Intent(this, VmActivity::class.java).putExtra(VmActivity.ID, vm.id).putExtra(VmActivity.NAME, vm.name))
    }

    private fun menu(anchor: View, vm: Vm) = PopupMenu(this, anchor).run {
        menu.add("Edit").setOnMenuItemClickListener {
            startActivity(Intent(this@MainActivity, EditActivity::class.java).putExtra(EditActivity.ID, vm.id))
            true
        }
        menu.add("Duplicate").setOnMenuItemClickListener { work("Copying the disk…") { vms.duplicate(vm) }; true }
        menu.add("Delete").setOnMenuItemClickListener {
            confirm("Delete ${vm.name}?", "This erases its disk and everything on it. The ISO file stays on your phone.", "Delete") {
                work("Deleting…") { vms.delete(vm) }
            }
            true
        }
        show()
    }

    private fun work(message: String, job: () -> Unit) {
        val body = row(this, ProgressBar(this), label(this, message).margins(left = 16)).apply { setPadding(dp(24), dp(24), dp(24), dp(24)) }
        val busy = AlertDialog.Builder(this).setView(body).setCancelable(false).show()
        load({ busy.dismiss(); alert(it) }, job) { busy.dismiss(); reload() }
    }
}

fun guestName(guest: String) = when (guest) {
    "linux" -> "Linux"
    "windows" -> "Windows"
    else -> "Other system"
}
