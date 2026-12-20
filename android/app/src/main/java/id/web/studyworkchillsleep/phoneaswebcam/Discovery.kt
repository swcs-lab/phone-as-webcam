package id.web.studyworkchillsleep.phoneaswebcam

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import java.net.DatagramPacket
import java.net.Inet4Address
import java.net.Inet6Address
import java.net.InetAddress
import java.net.MulticastSocket
import java.net.NetworkInterface
import java.util.concurrent.atomic.AtomicBoolean

/** UDP multicast (v4/v6) + DNS-SD advertisement for _iriunwebcam._tcp. port 4699. */
class Discovery(
    context: Context,
    private val uid: ByteArray,
    private val uidHex: String,
    private val deviceName: String,
    private val onLog: (String) -> Unit
) {
    private val appContext = context.applicationContext
    private val nsdManager = appContext.getSystemService(Context.NSD_SERVICE) as? NsdManager
    private val wifiManager = appContext.applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
    private val advertising = AtomicBoolean(false)
    private var nsdRegistered = false
    private var registrationListener: NsdManager.RegistrationListener? = null
    private var multicastLock: WifiManager.MulticastLock? = null
    private var udpThread: Thread? = null

    fun start() {
        if (!advertising.compareAndSet(false, true)) return
        registerNsd()
        acquireMulticastLock()
        val t = Thread({ udpLoop() }, "pw-discovery")
        t.isDaemon = true
        udpThread = t
        t.start()
    }

    fun stop() {
        if (!advertising.compareAndSet(true, false)) return
        unregisterNsd()
        releaseMulticastLock()
        udpThread?.interrupt()
        udpThread = null
    }

    private fun registerNsd() {
        val manager = nsdManager ?: return
        if (nsdRegistered) return
        try {
            // NsdManager requires a listener instance that is not still registered
            // with an async unregisterService(); allocate a fresh one per start().
            val listener = object : NsdManager.RegistrationListener {
                override fun onServiceRegistered(info: NsdServiceInfo) {
                    onLog("DNS-SD registered '${info.serviceName}'")
                }
                override fun onRegistrationFailed(info: NsdServiceInfo, errorCode: Int) {
                    onLog("DNS-SD registration failed ($errorCode)")
                }
                override fun onServiceUnregistered(info: NsdServiceInfo) {}
                override fun onUnregistrationFailed(info: NsdServiceInfo, errorCode: Int) {}
            }
            val info = NsdServiceInfo().apply {
                serviceName = uidHex
                serviceType = "_iriunwebcam._tcp."
                port = 4699
            }
            registrationListener = listener
            manager.registerService(info, NsdManager.PROTOCOL_DNS_SD, listener)
            nsdRegistered = true
        } catch (t: Throwable) {
            registrationListener = null
            onLog("DNS-SD registration error: ${t.message}")
        }
    }

    private fun unregisterNsd() {
        val manager = nsdManager
        val listener = registrationListener
        registrationListener = null
        if (!nsdRegistered || manager == null || listener == null) return
        nsdRegistered = false
        runCatching { manager.unregisterService(listener) }
    }

    private fun acquireMulticastLock() {
        try {
            val lock = wifiManager?.createMulticastLock("phone-as-webcam-mdns") ?: return
            lock.setReferenceCounted(false)
            lock.acquire()
            multicastLock = lock
        } catch (t: Throwable) {
            onLog("Multicast lock failed: ${t.message}")
        }
    }

    private fun releaseMulticastLock() {
        val lock = multicastLock
        multicastLock = null
        runCatching { if (lock?.isHeld == true) lock.release() }
    }

    private fun udpLoop() {
        val block = Proto.deviceBlock(uid, deviceName)
        while (advertising.get()) {
            sendOnce(block)
            try {
                Thread.sleep(2000)
            } catch (_: InterruptedException) {
                break
            }
        }
    }

    private fun sendOnce(block: ByteArray) {
        val interfaces = try {
            NetworkInterface.getNetworkInterfaces()?.toList().orEmpty()
        } catch (_: Throwable) {
            return
        }
        val v4Group = runCatching { InetAddress.getByName("239.255.188.58") }.getOrNull()
        val v6Group = runCatching { InetAddress.getByName("ff02::2:d644") }.getOrNull()
        for (ni in interfaces) {
            val name = ni.name
            if (!ni.isUp || ni.isLoopback) continue
            val lower = name.lowercase()
            // Wi-Fi is the primary discovery path; USB tether/RNDIS interfaces are skipped
            // like the reference discovery filter (ADB USB still works through the host).
            if (lower.contains("rndis") || lower.startsWith("usb")) continue
            val addresses = try { ni.inetAddresses.toList() } catch (_: Throwable) { continue }
            if (addresses.any { it is Inet4Address } && v4Group != null) {
                runCatching {
                    MulticastSocket().use { socket ->
                        socket.networkInterface = ni
                        socket.timeToLive = 1
                        socket.send(DatagramPacket(block, block.size, v4Group, 4698))
                    }
                }
            }
            if (addresses.any { it is Inet6Address } && v6Group != null) {
                runCatching {
                    MulticastSocket().use { socket ->
                        socket.networkInterface = ni
                        socket.timeToLive = 1
                        socket.send(DatagramPacket(block, block.size, v6Group, 4698))
                    }
                }
            }
        }
    }
}
