package sh.libretab.app

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build
import android.os.ParcelFileDescriptor
import android.util.Log
import java.io.IOException
import java.net.InetSocketAddress
import java.net.NetworkInterface
import java.net.ServerSocket
import java.net.Socket
import kotlin.concurrent.thread
import uniffi.libretab_android.TabletIdentity
import uniffi.libretab_android.protocolVersion

/**
 * Wi-Fi listener: advertises the app with DNS-SD and accepts TCP connections.
 *
 * The host discovers the service over mDNS and dials the advertised port; the
 * bytes that arrive are the same Noise/framing stream ADB carries, so nothing
 * below this class changes (ADR-0035). The table's static public key goes in
 * the TXT record so the host can pick the right stored key before the
 * reconnect handshake.
 *
 * The socket is bound to an ephemeral port and the address is shown in the UI
 * as well, so a network that blocks multicast can still be used by typing the
 * address on the host.
 */
class WifiListener(
    context: Context,
    private val identity: TabletIdentity,
    private val handOff: (Int) -> Unit,
) {
    private val nsd = context.applicationContext
        .getSystemService(Context.NSD_SERVICE) as NsdManager
    private var server: ServerSocket? = null
    private var acceptThread: Thread? = null
    private var registration: NsdManager.RegistrationListener? = null
    @Volatile private var running = false

    /** `address:port` for the UI, or null when the listener could not bind. */
    val address: String?
        get() = server?.let { socket ->
            val port = socket.localPort
            localAddress()?.let { "$it:$port" }
        }

    /**
     * Bind and advertise. Returns a one-line Wi-Fi status for the UI.
     *
     * Failure is not fatal: ADB still works, and [address] is null.
     */
    fun start(): String {
        val socket = try {
            ServerSocket().apply {
                reuseAddress = true
                bind(InetSocketAddress(0))
            }
        } catch (e: IOException) {
            Log.w(TAG, "could not bind the Wi-Fi listener", e)
            return "Wi-Fi unavailable: ${e.message}"
        }
        server = socket
        running = true
        acceptThread = thread(name = "libretab-wifi-accept") { acceptLoop(socket) }

        val address = address
        val advertised = register(socket.localPort)
        return when {
            address == null -> "Wi-Fi port ${socket.localPort} (no address found)"
            advertised -> "Wi-Fi $address"
            else -> "Wi-Fi $address (mDNS unavailable)"
        }
    }

    /** Stop accepting, close the listening socket and withdraw the advert. */
    fun stop() {
        running = false
        registration?.let { listener ->
            try {
                nsd.unregisterService(listener)
            } catch (e: IllegalArgumentException) {
                Log.w(TAG, "could not unregister the mDNS service", e)
            }
        }
        registration = null
        try {
            server?.close()
        } catch (e: IOException) {
            Log.w(TAG, "closing the Wi-Fi listener failed", e)
        }
        acceptThread?.join(THREAD_JOIN_MS)
        acceptThread = null
        server = null
    }

    private fun acceptLoop(server: ServerSocket) {
        while (running) {
            val socket = try {
                server.accept()
            } catch (e: IOException) {
                if (running) Log.i(TAG, "Wi-Fi accept failed: ${e.message}")
                null
            } ?: break
            handOver(socket)
        }
    }

    /**
     * Duplicate the connection's descriptor and close the Java socket.
     *
     * `ParcelFileDescriptor.fromSocket` wraps the socket's own descriptor
     * without duplicating it, so detaching that directly and then closing the
     * `Socket` would close the descriptor Rust is reading. Duplicate first,
     * mark the wrapper closed without touching the descriptor, then let the
     * Java socket close its copy.
     */
    private fun handOver(socket: Socket) {
        try {
            // A scanner must not hold the accept thread forever; Rust clears
            // this once the handshake has finished.
            socket.soTimeout = HANDSHAKE_TIMEOUT_MS
        } catch (e: IOException) {
            Log.w(TAG, "could not set the handshake timeout", e)
        }

        val fd = try {
            val borrowed = ParcelFileDescriptor.fromSocket(socket)
            if (borrowed == null) {
                Log.w(TAG, "the Wi-Fi socket has no descriptor")
                socket.close()
                return
            }
            // The Socket still owns the original descriptor, so detaching in a
            // `finally` prevents the wrapper from closing it again on any path,
            // including `dup` failing. Only the duplicate is handed to Rust.
            val duplicate = try {
                ParcelFileDescriptor.dup(borrowed.fileDescriptor)
            } finally {
                borrowed.detachFd()
            }
            duplicate.detachFd()
        } catch (e: IOException) {
            Log.w(TAG, "could not duplicate the Wi-Fi socket", e)
            null
        } finally {
            try {
                socket.close()
            } catch (e: IOException) {
                Log.w(TAG, "closing the accepted Wi-Fi socket failed", e)
            }
        }
        if (fd == null) return
        if (running) {
            handOff(fd)
        } else {
            ParcelFileDescriptor.adoptFd(fd).close()
        }
    }

    /** Register `_libretab._tcp`; returns false when Android rejects it. */
    private fun register(port: Int): Boolean {
        val info = NsdServiceInfo().apply {
            // The short fingerprint keeps two identical tablets distinguishable
            // on the same network; Android renames it on a collision anyway.
            serviceName = "${Build.MODEL ?: "LibreTab"} (${identity.publicKeyFingerprint()})"
            serviceType = SERVICE_TYPE
            setPort(port)
            setAttribute("v", protocolVersion())
            setAttribute("fp", identity.publicKeyHex())
            setAttribute("name", Build.MODEL ?: "Android tablet")
        }
        val listener = object : NsdManager.RegistrationListener {
            override fun onServiceRegistered(info: NsdServiceInfo) {
                Log.i(TAG, "advertising ${info.serviceName} as $SERVICE_TYPE")
            }

            override fun onRegistrationFailed(info: NsdServiceInfo, errorCode: Int) {
                Log.w(TAG, "mDNS registration failed with code $errorCode")
            }

            override fun onServiceUnregistered(info: NsdServiceInfo) = Unit

            override fun onUnregistrationFailed(info: NsdServiceInfo, errorCode: Int) {
                Log.w(TAG, "mDNS unregistration failed with code $errorCode")
            }
        }
        registration = listener
        return try {
            nsd.registerService(info, NsdManager.PROTOCOL_DNS_SD, listener)
            true
        } catch (e: IllegalArgumentException) {
            Log.w(TAG, "Android rejected the mDNS service description", e)
            registration = null
            false
        }
    }

    /**
     * A site-local IPv4 address, or any non-loopback IPv4 if there is none.
     *
     * `NetworkInterface` reflects the interface the socket actually uses; there
     * is no need for the deprecated `WifiManager` address helper.
     */
    private fun localAddress(): String? {
        val interfaces = try {
            NetworkInterface.getNetworkInterfaces()
        } catch (e: IOException) {
            Log.w(TAG, "could not list network interfaces", e)
            return null
        } ?: return null

        var fallback: String? = null
        for (iface in interfaces) {
            if (!iface.isUp || iface.isLoopback) continue
            for (address in iface.inetAddresses) {
                val host = address as? java.net.Inet4Address ?: continue
                if (host.isLoopbackAddress || host.isLinkLocalAddress) continue
                val text = host.hostAddress ?: continue
                if (host.isSiteLocalAddress) return text
                fallback = fallback ?: text
            }
        }
        return fallback
    }

    private companion object {
        const val TAG = "LibreTab"
        const val SERVICE_TYPE = "_libretab._tcp."
        const val HANDSHAKE_TIMEOUT_MS = 10_000
        const val THREAD_JOIN_MS = 2_000L
    }
}
