package id.web.studyworkchillsleep.phoneaswebcam

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.text.InputType
import android.text.SpannableString
import android.text.Spanned
import android.text.style.ForegroundColorSpan
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.EditText
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView

/**
 * Native Android UI, styled with the P.A.W. brand (brand/guidelines.md):
 * Paper background, Ink type, Signal accent, Space Grotesk + JetBrains Mono.
 *
 * Behaviour is unchanged from the earlier minimal UI: start/stop service,
 * optional passcode, live status and sensor-orientation status.
 */
class MainActivity : Activity() {
    private lateinit var statusView: TextView
    private lateinit var statusDot: View
    private lateinit var passcodeEdit: EditText
    private lateinit var deviceNameEdit: EditText
    private lateinit var pairNotice: TextView
    private lateinit var startButton: Button
    private lateinit var stopButton: Button
    private val handler = Handler(Looper.getMainLooper())
    private var pendingStartWithPasscode: String? = null
    private var pendingScanAfterPermission = false
    private var pairingThread: Thread? = null

    private val paper = Color.parseColor("#F7F7F4")
    private val ink = Color.parseColor("#111111")
    private val signal = Color.parseColor("#FF4F1F")
    private val graphite = Color.parseColor("#454540")
    private val mist = Color.parseColor("#E4E3DC")
    private val white = Color.parseColor("#FFFFFF")

    private val poll = object : Runnable {
        override fun run() {
            refreshUi()
            handler.postDelayed(this, 400)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.statusBarColor = paper
        window.navigationBarColor = paper
        @Suppress("DEPRECATION")
        window.decorView.systemUiVisibility = window.decorView.systemUiVisibility or
            View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR or View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            window.isNavigationBarContrastEnforced = false
        }

        val scroll = ScrollView(this).apply {
            isFillViewport = true
            setBackgroundColor(paper)
            layoutParams = ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
        }
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(24), dp(28), dp(24), dp(28))
            layoutParams = ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT)
        }
        scroll.addView(root)

        root.addView(buildHeader())
        root.addView(buildDescriptor())
        root.addView(buildIntro())
        root.addView(buildFormCard())
        root.addView(buildStatusCard())
        root.addView(buildFooter())

        setContentView(scroll)
    }

    // ---------------------------------------------------------------------
    // Branded layout
    // ---------------------------------------------------------------------

    private fun buildHeader(): View {
        val header = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        val badge = ImageView(this).apply {
            setImageResource(R.mipmap.ic_launcher)
            contentDescription = getString(R.string.app_name)
            layoutParams = LinearLayout.LayoutParams(dp(60), dp(60))
        }
        header.addView(badge)

        val titles = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(14), 0, 0, 0)
        }
        val title = TextView(this).apply {
            text = getString(R.string.app_name)
            applyType(R.font.space_grotesk_bold, 27f, ink)
        }
        val tagline = TextView(this).apply {
            val full = getString(R.string.brand_tagline)
            val spannable = SpannableString(full)
            if (full.endsWith(".")) {
                spannable.setSpan(
                    ForegroundColorSpan(signal),
                    full.length - 1,
                    full.length,
                    Spanned.SPAN_EXCLUSIVE_EXCLUSIVE,
                )
            }
            text = spannable
            applyType(R.font.space_grotesk_medium, 15f, ink)
            setPadding(0, dp(3), 0, 0)
        }
        titles.addView(title)
        titles.addView(tagline)
        header.addView(titles)
        return header
    }

    private fun buildDescriptor(): View {
        // Signal stays a graphic accent: a small dot + Graphite label, never
        // small Signal text on Paper (contrast 3.1:1, brand/guidelines.md).
        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, dp(22), 0, 0)
        }
        row.addView(View(this).apply {
            layoutParams = LinearLayout.LayoutParams(dp(6), dp(6)).apply { marginEnd = dp(8) }
            background = oval(signal)
        })
        row.addView(TextView(this).apply {
            text = getString(R.string.descriptor)
            applyType(R.font.jetbrains_mono_medium, 10f, graphite, letterSpacingEm = 0.16f)
        })
        return row
    }

    private fun buildIntro(): TextView = TextView(this).apply {
        text = getString(R.string.brand_intro)
        applyType(R.font.space_grotesk_medium, 13f, graphite)
        setLineSpacing(dp(3).toFloat(), 1f)
        setPadding(0, dp(8), 0, dp(18))
    }

    private fun buildFormCard(): View {
        val card = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(18), dp(18), dp(18), dp(18))
            background = rounded(white, mist, dp(18), dp(1))
        }

        val nameLabel = TextView(this).apply {
            text = getString(R.string.device_name_label)
            applyType(R.font.jetbrains_mono_medium, 11f, graphite, letterSpacingEm = 0.12f)
        }
        card.addView(nameLabel)
        val storedName = getSharedPreferences("sender", MODE_PRIVATE)
            .getString("device_name", null)
            ?.takeIf { it.isNotBlank() }
            ?: (Build.MODEL?.takeIf { it.isNotBlank() } ?: "Android")
        deviceNameEdit = EditText(this).apply {
            hint = getString(R.string.device_name_hint)
            inputType = InputType.TYPE_CLASS_TEXT
            setSingleLine(true)
            setText(storedName)
            applyType(R.font.space_grotesk_medium, 15f, ink)
            setHintTextColor(Color.parseColor("#77776F"))
            setPadding(dp(14), dp(12), dp(14), dp(12))
            minimumHeight = dp(48)
            background = rounded(paper, mist, dp(12), dp(1))
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { topMargin = dp(8) }
        }
        card.addView(deviceNameEdit)

        val passLabel = TextView(this).apply {
            text = getString(R.string.passcode_label)
            applyType(R.font.jetbrains_mono_medium, 11f, graphite, letterSpacingEm = 0.12f)
            setPadding(0, dp(16), 0, 0)
        }
        card.addView(passLabel)

        passcodeEdit = EditText(this).apply {
            hint = getString(R.string.passcode_hint)
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
            setSingleLine(true)
            setText(getSharedPreferences("sender", MODE_PRIVATE).getString("passcode", "") ?: "")
            applyType(R.font.space_grotesk_medium, 15f, ink)
            setHintTextColor(Color.parseColor("#77776F"))
            setPadding(dp(14), dp(12), dp(14), dp(12))
            minimumHeight = dp(48)
            background = rounded(paper, mist, dp(12), dp(1))
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { topMargin = dp(8) }
        }
        card.addView(passcodeEdit)

        val buttons = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(0, dp(14), 0, 0)
        }
        startButton = Button(this).apply {
            text = getString(R.string.start)
            isAllCaps = false
            applyType(R.font.space_grotesk_bold, 15f, ink)
            backgroundTintList = null
            background = rounded(signal, null, dp(14), 0)
            stateListAnimator = null
            minimumHeight = dp(50)
            setPadding(dp(10), dp(12), dp(10), dp(12))
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply {
                marginEnd = dp(6)
            }
            setOnClickListener { requestPermissionsAndStart() }
        }
        stopButton = Button(this).apply {
            text = getString(R.string.stop)
            isAllCaps = false
            applyType(R.font.space_grotesk_bold, 15f, ink)
            backgroundTintList = null
            background = rounded(white, mist, dp(14), dp(1))
            stateListAnimator = null
            minimumHeight = dp(50)
            setPadding(dp(10), dp(12), dp(10), dp(12))
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply {
                marginStart = dp(6)
            }
            setOnClickListener {
                startService(Intent(this@MainActivity, SenderService::class.java).setAction(SenderService.ACTION_STOP))
            }
        }
        buttons.addView(startButton)
        buttons.addView(stopButton)
        card.addView(buttons)

        val scanButton = Button(this).apply {
            text = getString(R.string.scan_qr)
            isAllCaps = false
            applyType(R.font.space_grotesk_bold, 15f, ink)
            backgroundTintList = null
            background = rounded(white, mist, dp(14), dp(1))
            stateListAnimator = null
            minimumHeight = dp(48)
            setPadding(dp(10), dp(10), dp(10), dp(10))
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { topMargin = dp(10) }
            setOnClickListener { requestScan() }
        }
        card.addView(scanButton)
        pairNotice = TextView(this).apply {
            text = ""
            applyType(R.font.space_grotesk_medium, 12.5f, graphite)
            setPadding(0, dp(8), 0, 0)
        }
        card.addView(pairNotice)
        return card
    }

    private fun buildStatusCard(): View {
        val card = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(18), dp(16), dp(18), dp(16))
            background = rounded(white, mist, dp(18), dp(1))
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { topMargin = dp(14) }
        }
        val labelRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        statusDot = View(this).apply {
            layoutParams = LinearLayout.LayoutParams(dp(8), dp(8)).apply { marginEnd = dp(8) }
            background = oval(mist)
        }
        labelRow.addView(statusDot)
        labelRow.addView(TextView(this).apply {
            text = getString(R.string.status_label)
            applyType(R.font.jetbrains_mono_medium, 10f, graphite, letterSpacingEm = 0.16f)
        })
        card.addView(labelRow)

        statusView = TextView(this).apply {
            text = "Stopped"
            applyType(R.font.space_grotesk_medium, 14f, ink)
            setLineSpacing(dp(3).toFloat(), 1f)
            setPadding(0, dp(8), 0, 0)
        }
        card.addView(statusView)
        return card
    }

    private fun buildFooter(): View {
        val footer = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(0, dp(20), 0, dp(8))
        }
        footer.addView(TextView(this).apply {
            text = getString(R.string.footer_hint)
            applyType(R.font.space_grotesk_medium, 12.5f, graphite)
            setLineSpacing(dp(2).toFloat(), 1f)
        })
        footer.addView(TextView(this).apply {
            text = getString(R.string.footer_command)
            applyType(R.font.jetbrains_mono_medium, 11f, ink, letterSpacingEm = 0.01f)
            setPadding(0, dp(8), 0, 0)
            setTextIsSelectable(true)
        })
        return footer
    }

    // ---------------------------------------------------------------------
    // Small styling helpers (no AndroidX dependencies)
    // ---------------------------------------------------------------------

    private fun dp(value: Int): Int = (value * resources.displayMetrics.density + 0.5f).toInt()

    private fun TextView.applyType(fontRes: Int, sizeSp: Float, color: Int, letterSpacingEm: Float = 0f) {
        typeface = resources.getFont(fontRes) as Typeface
        textSize = sizeSp
        setTextColor(color)
        if (letterSpacingEm != 0f) letterSpacing = letterSpacingEm
        includeFontPadding = false
    }

    private fun rounded(fill: Int, stroke: Int?, radiusPx: Int, strokePx: Int): GradientDrawable =
        GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadius = radiusPx.toFloat()
            setColor(fill)
            if (stroke != null && strokePx > 0) setStroke(strokePx, stroke)
        }

    private fun oval(fill: Int): GradientDrawable = GradientDrawable().apply {
        shape = GradientDrawable.OVAL
        setColor(fill)
    }

    // ---------------------------------------------------------------------
    // Behaviour (unchanged)
    // ---------------------------------------------------------------------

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
        val deviceName = deviceNameEdit.text.toString().trim().ifEmpty {
            Build.MODEL?.takeIf { it.isNotBlank() } ?: "Android"
        }
        getSharedPreferences("sender", MODE_PRIVATE).edit()
            .putString("device_name", deviceName)
            .apply()
        val intent = Intent(this, SenderService::class.java)
            .setAction(SenderService.ACTION_START)
            .putExtra(SenderService.EXTRA_PASSCODE, passcode)
            .putExtra(SenderService.EXTRA_DEVICE_NAME, deviceName)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            startForegroundService(intent)
        } else {
            startService(intent)
        }
    }

    private fun requestScan() {
        if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            pendingScanAfterPermission = true
            requestPermissions(arrayOf(Manifest.permission.CAMERA), REQUEST_SCAN_PERMISSIONS)
            return
        }
        launchScanner()
    }

    private fun launchScanner() {
        pairNotice.text = ""
        @Suppress("DEPRECATION")
        startActivityForResult(Intent(this, QrScannerActivity::class.java), REQUEST_SCAN_QR)
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        @Suppress("DEPRECATION")
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode != REQUEST_SCAN_QR) return
        if (resultCode != RESULT_OK) {
            pairNotice.text = "QR scan cancelled"
            return
        }
        val offer = data?.getStringExtra(QrScannerActivity.EXTRA_QR)?.let { PairingProtocol.parseOffer(it) }
        if (offer == null) {
            pairNotice.text = "Not a phone-as-webcam pairing QR code"
            return
        }
        pairNotice.text = "Pairing with desktop…"
        if (!SenderService.running) {
            startSender(passcodeEdit.text.toString())
        }
        pairingThread?.interrupt()
        val worker = Thread({
            val deadline = SystemClock.elapsedRealtime() + 5000L
            while ((!SenderService.running || !SenderService.serverReady) &&
                SystemClock.elapsedRealtime() < deadline
            ) {
                try {
                    Thread.sleep(50)
                } catch (_: InterruptedException) {
                    return@Thread
                }
            }
            if (!SenderService.running || !SenderService.serverReady) {
                if (!isFinishing && !isDestroyed) {
                    runOnUiThread {
                        pairNotice.text = "Could not start sending; tap Start sending and retry the QR scan."
                    }
                }
                return@Thread
            }
            val result = PairingProtocol.send(offer)
            if (isFinishing || isDestroyed) return@Thread
            runOnUiThread {
                pairNotice.text = when (result) {
                    is PairingProtocol.SendResult.Ok -> "Paired — waiting for desktop to connect"
                    is PairingProtocol.SendResult.Rejected ->
                        if (result.code == "expired") {
                            "QR code expired — press Regenerate on the desktop and scan again"
                        } else {
                            "Pairing rejected — scan a fresh QR code from the desktop"
                        }
                    is PairingProtocol.SendResult.Failed ->
                        "Pairing failed; make sure the phone and desktop are on the same Wi-Fi network"
                }
            }
        }, "pw-pair")
        pairingThread = worker
        worker.start()
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode == REQUEST_SCAN_PERMISSIONS) {
            val granted = checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED
            if (granted && pendingScanAfterPermission) {
                pendingScanAfterPermission = false
                launchScanner()
            } else if (!granted) {
                pendingScanAfterPermission = false
                pairNotice.text = "Camera permission is required to scan the QR code."
            }
            return
        }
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

    override fun onDestroy() {
        pairingThread?.interrupt()
        pairingThread = null
        super.onDestroy()
    }

    private fun refreshUi() {
        val running = SenderService.running
        statusView.text = listOf(SenderService.statusText, SenderService.orientationStatus)
            .filter { it.isNotBlank() }
            .joinToString("\n")
        statusDot.background = oval(if (running) signal else mist)
        startButton.isEnabled = !running
        startButton.alpha = if (running) 0.4f else 1f
        stopButton.isEnabled = running
        stopButton.alpha = if (running) 1f else 0.45f
        passcodeEdit.isEnabled = !running
        passcodeEdit.alpha = if (running) 0.55f else 1f
        deviceNameEdit.isEnabled = !running
        deviceNameEdit.alpha = if (running) 0.55f else 1f
    }

    companion object {
        private const val REQUEST_PERMISSIONS = 4699
        private const val REQUEST_SCAN_PERMISSIONS = 4700
        private const val REQUEST_SCAN_QR = 4701
    }
}
