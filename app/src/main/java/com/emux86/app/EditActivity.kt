package com.emux86.app

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.provider.OpenableColumns
import android.text.InputType
import android.view.View
import android.widget.ArrayAdapter
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.Spinner
import android.widget.Switch
import android.widget.TextView
import org.json.JSONObject

/** Creates a VM, or edits one when started with [ID]. */
class EditActivity : Activity() {
    companion object {
        const val ID = "id"
        private val GUESTS = listOf("linux" to "Linux", "windows" to "Windows", "other" to "Something else")
        private val FIRMWARE = listOf("bios" to "BIOS (works with most systems)", "uefi" to "UEFI")
    }

    private lateinit var vms: Vms
    private var vm = Vm()
    private var isoUri: String? = null
    private var isoName: String? = null

    private lateinit var name: EditText
    private lateinit var guest: Spinner
    private lateinit var isoText: TextView
    private lateinit var isoRemove: View
    private lateinit var autoRam: Switch
    private lateinit var ram: EditText
    private lateinit var cpus: Spinner
    private lateinit var disk: EditText
    private lateinit var firmware: Spinner
    private lateinit var network: Switch
    private lateinit var isoFirst: Switch
    private lateinit var error: TextView

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        vms = Vms(this)
        val id = intent.getStringExtra(ID)
        load({ alert(it) { finish() } }, { (id?.let { vms.get(it) } ?: Vm()) to vms.memoryPlan() }) { (loaded, plan) ->
            vm = loaded
            build(plan)
        }
    }

    private fun build(plan: MemoryPlan) {
        val cores = Runtime.getRuntime().availableProcessors().coerceIn(1, 8)
        name = field(vm.name, InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_CAP_SENTENCES)
        guest = choice(GUESTS.map { it.second }, GUESTS.indexOfFirst { it.first == vm.guest })
        isoText = label(this, "", 15f)
        isoRemove = button(this, "Remove", Look.QUIET) { setIso(null, null) }
        val pick = button(this, "Choose ISO", Look.QUIET) { pickIso() }
        autoRam = toggle("Automatic (about ${plan.recommendedMb} MB right now)", vm.autoRam)
        ram = field(vm.ramMb.coerceAtMost(plan.maxMb).toString(), InputType.TYPE_CLASS_NUMBER)
        val ramGroup = column(this, hint("MB, up to ${plan.maxMb} on this phone"), ram)
        fun showRam() { ramGroup.visibility = if (autoRam.isChecked) View.GONE else View.VISIBLE }
        autoRam.setOnCheckedChangeListener { _, _ -> showRam() }
        cpus = choice((1..cores).map { it.toString() }, vm.cpus.coerceAtMost(cores) - 1)
        disk = field(vm.diskGb.toString(), InputType.TYPE_CLASS_NUMBER)
        firmware = choice(FIRMWARE.map { it.second }, FIRMWARE.indexOfFirst { it.first == vm.firmware })
        network = toggle("Let this VM use the internet", vm.network)
        isoFirst = toggle("Always start from the ISO", vm.isoFirst)
        error = label(this, "", 15f, R.color.danger).apply { accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE }

        val form = column(
            this,
            label(this, if (vm.id.isEmpty()) "New virtual machine" else "Edit virtual machine", 24f, bold = true),
            title("Name", name), name,
            title("System"), guest,
            title("Disc"), isoText, row(this, pick, isoRemove),
            title("Memory"), autoRam, ramGroup,
            title("Processor cores", cpus), cpus,
            title("Disk size in GB", disk), disk,
            hint("Only uses space as the VM fills it. ${vms.freeDiskGb()} GB free on this phone."),
            title("Startup"), firmware, isoFirst,
            title("Network"), network,
            hint("Off is safest. When on, the VM can also reach this phone's own services and other devices on your Wi-Fi."),
            error.margins(top = 16),
        ).apply { setPadding(dp(20), dp(20), dp(20), dp(20)) }

        val scroll = ScrollView(this).apply { addView(form) }
        val save = button(this, "Save", Look.FILLED) { save() }
        val cancel = button(this, "Cancel", Look.QUIET) { finish() }
        val bar = row(this, cancel, save).apply { setPadding(dp(20), dp(8), dp(20), dp(16)) }
        cancel.layoutParams = grow()
        save.layoutParams = grow().apply { leftMargin = dp(12) }
        val root = column(this, scroll, bar)
        (scroll.layoutParams as LinearLayout.LayoutParams).apply { height = 0; weight = 1f }
        showRam()
        setIso(vm.isoUri, vm.isoName)
        showInset(root)
    }

    private fun setIso(uri: String?, name: String?) {
        isoUri = uri
        isoName = name
        isoText.text = name ?: "No disc chosen"
        isoRemove.visibility = if (uri == null) View.GONE else View.VISIBLE
    }

    private fun pickIso() {
        val pick = Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*")
        try {
            startActivityForResult(pick, 1)
        } catch (e: android.content.ActivityNotFoundException) {
            alert("This device has no file picker.")
        }
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(request: Int, result: Int, data: Intent?) {
        val uri = data?.data ?: return
        isoText.text = "Checking the file…"
        load({ setIso(isoUri, isoName); error.text = it }, { check(uri) }) { (file, info) ->
            error.text = ""
            setIso(uri.toString(), file)
            if (name.text.isBlank()) name.setText(info.getString("label").ifEmpty { file.removeSuffix(".iso") }.take(60))
            if (!info.getBoolean("bios")) firmware.setSelection(1)
        }
    }

    private fun check(uri: Uri): Pair<String, JSONObject> {
        val info = contentResolver.openFileDescriptor(uri, "r")!!.use { JSONObject(Native.inspectIso(it.fd)) }
        contentResolver.takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION)
        val file = contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
            ?.use { if (it.moveToFirst()) it.getString(0) else null }
        return (file ?: "Disc image") to info
    }

    private fun save() {
        val edited = vm.copy(
            name = name.text.toString().trim(),
            guest = GUESTS[guest.selectedItemPosition].first,
            firmware = FIRMWARE[firmware.selectedItemPosition].first,
            autoRam = autoRam.isChecked,
            ramMb = ram.text.toString().toIntOrNull() ?: 0,
            cpus = cpus.selectedItemPosition + 1,
            diskGb = disk.text.toString().toIntOrNull() ?: 0,
            network = network.isChecked,
            isoFirst = isoFirst.isChecked,
            isoUri = isoUri,
            isoName = isoName,
        )
        error.text = ""
        load({ error.text = it }, { vms.save(edited) }) { finish() }
    }

    private fun title(text: String, labels: View? = null) = label(this, text, 15f, bold = true).margins(top = 24, bottom = 4).also {
        if (labels != null) {
            labels.id = View.generateViewId()
            (it as TextView).labelFor = labels.id
        }
    }

    private fun hint(text: String) = label(this, text, 14f, R.color.muted).margins(top = 4)

    private fun field(value: String, type: Int) = EditText(this).apply {
        inputType = type
        setSingleLine()
        setText(value)
        minimumHeight = dp(48)
    }

    private fun choice(options: List<String>, selected: Int) = Spinner(this).apply {
        adapter = ArrayAdapter(context, android.R.layout.simple_spinner_item, options).apply {
            setDropDownViewResource(android.R.layout.simple_spinner_dropdown_item)
        }
        setSelection(selected.coerceAtLeast(0))
        minimumHeight = dp(48)
    }

    private fun toggle(text: String, on: Boolean) = Switch(this).apply {
        this.text = text
        textSize = 15f
        isChecked = on
        minimumHeight = dp(48)
    }
}
