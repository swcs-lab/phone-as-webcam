package dev.phoneaswebcam.sender

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.text.InputType
import android.view.Gravity
import android.view.ViewGroup
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.TextView

/** Minimal native UI: start/stop service, passcode, live status. */
class MainActivity : Activity() {
    private lateinit var statusView: TextView
    private lateinit var passcodeEdit: EditText
    private lateinit var startButton: Button
    private lateinit var stopButton: Button
    private val handler = Handler(Looper.getMainLooper())
    private var pendingStartWithPasscode: String? = null

    private val poll = object : Runnable {
        override fun run() {
            refreshUi()
            handler.postDelayed(this, 400)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(48, 64, 48, 48)
            layoutParams = ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
        }
        val title = TextView(this).apply {
            text = "phone-as-webcam"
            textSize = 26f
            setTextColor(Color.rgb(20, 20, 20))
            gravity = Gravity.CENTER_HORIZONTAL
        }
        root.addView(title)
        val hint = TextView(this).apply {
            text = "Clean-room Android sender. Orientation follows the device sensors (independent of rotation lock; screen-off delivery depends on OEM restrictions); hold the phone in landscape for the widest view, portrait is upright and center-cropped. Start the desktop host/GUI and connect to this phone on port 4699."
            textSize = 14f
            setTextColor(Color.rgb(70, 70, 70))
            setPadding(0, 16, 0, 24)
        }
        root.addView(hint)
        val passLabel = TextView(this).apply { text = "Passcode (optional)"; textSize = 14f }
        root.addView(passLabel)
        passcodeEdit = EditText(this).apply {
            setHint("Leave empty for no passcode")
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
            setSingleLine(true)
            setText(getSharedPreferences("sender", MODE_PRIVATE).getString("passcode", "") ?: "")
            layoutParams = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT)
        }
        root.addView(passcodeEdit)
        val buttons = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(0, 24, 0, 24)
        }
        startButton = Button(this).apply {
            text = "Start"
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
            setOnClickListener { requestPermissionsAndStart() }
        }
        stopButton = Button(this).apply {
            text = "Stop"
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
            setOnClickListener {
                startService(Intent(this@MainActivity, SenderService::class.java).setAction(SenderService.ACTION_STOP))
            }
        }
        buttons.addView(startButton)
        buttons.addView(stopButton)
        root.addView(buttons)
        statusView = TextView(this).apply {
            text = "Stopped"
            textSize = 15f
            setTextColor(Color.rgb(10, 80, 30))
            setPadding(0, 8, 0, 8)
        }
        root.addView(statusView)
        val footer = TextView(this).apply {
            text = "Desktop: phone-as-webcam --connect <phone-ip>:4699 (or use the GUI / discover)."
            textSize = 12f
            setTextColor(Color.rgb(100, 100, 100))
            setPadding(0, 24, 0, 0)
        }
        root.addView(footer)
        setContentView(root)
    }

    private fun requiredPermissions(): Array<String> {
        val list = mutableListOf(Manifest.permission.CAMERA, Manifest.permission.RECORD_AUDIO)
        if (Build.VERSION.SDK_INT >= 33) list.add(Manifest.permission.POST_NOTIFICATIONS)
        return list.toTypedArray()
    }

    private fun missingPermissions(): List<String> =
        requiredPermissions().filter { checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED }

    private fun requestPermissionsAndStart() {
        val missing = missingPermissions()
        if (missing.isNotEmpty()) {
            pendingStartWithPasscode = passcodeEdit.text.toString()
            requestPermissions(missing.toTypedArray(), REQUEST_PERMISSIONS)
            return
        }
        startSender(passcodeEdit.text.toString())
    }

    private fun startSender(passcode: String) {
        val intent = Intent(this, SenderService::class.java)
            .setAction(SenderService.ACTION_START)
            .putExtra(SenderService.EXTRA_PASSCODE, passcode)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            startForegroundService(intent)
        } else {
            startService(intent)
        }
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode != REQUEST_PERMISSIONS) return
        val pass = pendingStartWithPasscode
        pendingStartWithPasscode = null
        val cameraGranted = checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED
        if (cameraGranted) {
            startSender(pass ?: passcodeEdit.text.toString())
        } else {
            statusView.text = "Camera permission is required to start."
        }
    }

    override fun onResume() {
        super.onResume()
        handler.post(poll)
    }

    override fun onPause() {
        handler.removeCallbacks(poll)
        super.onPause()
    }

    private fun refreshUi() {
        val running = SenderService.running
        statusView.text = listOf(SenderService.statusText, SenderService.orientationStatus)
            .filter { it.isNotBlank() }
            .joinToString("\n")
        startButton.isEnabled = !running
        stopButton.isEnabled = running
        passcodeEdit.isEnabled = !running
    }

    companion object {
        private const val REQUEST_PERMISSIONS = 4699
    }
}
