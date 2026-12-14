package sh.libretab.app

import android.content.Context
import android.media.MediaCodecList
import android.media.MediaFormat
import android.net.LocalServerSocket
import android.net.LocalSocket
import android.os.Build
import android.os.ParcelFileDescriptor
import android.util.Log
import android.view.MotionEvent
import android.view.SurfaceHolder
import androidx.compose.runtime.mutableStateOf
import java.io.IOException
import kotlin.concurrent.thread
import uniffi.libretab_android.DisplayMode
import uniffi.libretab_android.LinkRole
import uniffi.libretab_android.PendingPair
import uniffi.libretab_android.SessionEvent
import uniffi.libretab_android.TabletIdentity
import uniffi.libretab_android.TabletSession

/** What the UI shows. Immutable; replaced wholesale on every transition. */
data class LinkState(
    val status: String = "Starting",
    val detail: String? = null,
    val pairingCode: String? = null,
    val streaming: Boolean = false,
)

/**
 * Owns the tablet identity, the listening socket and the current session.
 *
 * The receive path is a dedicated thread (ADR-0010): `recvEvent` blocks on the
 * socket and hands H.264 access units straight to [VideoDecoder]. Pairing and
 * reconnect run on the accept thread, never on the UI thread.
 */
class LinkController(context: Context) {
    private val appContext = context.applicationContext
    private val nativeMode: DisplayMode
    private val identity: TabletIdentity

    val state = mutableStateOf(LinkState())

    @Volatile private var running = false
    @Volatile private var expectPairing = false
    private var server: LocalServerSocket? = null
    private var wifi: WifiListener? = null
    private var acceptThread: Thread? = null
    private var receiveThread: Thread? = null
    private var pending: PendingPair? = null
    private var session: TabletSession? = null
    private var decoder: VideoDecoder? = null

    init {
        val modes = tabletModes(appContext)
        nativeMode = modes.first()
        val lowLatency = probeLowLatencyDecoder(nativeMode)
        identity = TabletIdentity.loadOrCreate(
            appContext.filesDir.absolutePath,
            Build.MODEL ?: "Android tablet",
            modes,
            lowLatency,
            "0.1.0",
        )
        Log.i(TAG, "identity ${identity.publicKeyFingerprint()}, low-latency decode=$lowLatency")
    }

    /**
     * Start accepting host connections over ADB (`localabstract:libretab`) and
     * Wi-Fi (DNS-SD discovery plus TCP).
     */
    fun startListening() {
        if (running) return
        running = true
        server = LocalServerSocket(SOCKET_NAME)
        acceptThread = thread(name = "libretab-accept") { acceptLoop() }

        // Wi-Fi is additive: the app still works over ADB when the network is
        // locked down or mDNS is blocked.
        val wifiListener = WifiListener(appContext, identity) { fd -> handleConnection(fd) }
        wifi = wifiListener
        val detail = "ADB $SOCKET_NAME · ${wifiListener.start()}"
        state.value = LinkState(
            status = "Waiting for the host",
            detail = "$detail · key ${identity.publicKeyFingerprint()}",
        )
    }

    /** Next incoming connection pairs again, even if a host is already trusted. */
    fun pairNewHost() {
        expectPairing = true
        state.value = state.value.copy(
            status = "Waiting to pair",
            detail = "The next host connection will pair from scratch",
        )
    }

    /** Resolve the on-screen code comparison. Nothing is stored on rejection. */
    fun resolvePairing(accept: Boolean) {
        val pending = pending ?: return
        this.pending = null
        state.value = state.value.copy(pairingCode = null)
        if (!accept) {
            state.value = LinkState(status = "Pairing rejected")
            return
        }
        try {
            // Read the key before confirming: confirm() consumes the pairing,
            // so hostKey() afterwards would throw "already confirmed".
            val hostKey = pending.hostKey()
            val session = pending.confirm()
            // Only a confirmed pairing is trusted (and persisted).
            identity.setTrustedHostKey(hostKey)
            startSession(session)
        } catch (e: Exception) {
            reportError("Could not start the session", e)
        }
    }

    /** Detach from the current session, keeping the pairing. */
    fun disconnect() {
        try {
            session?.sendGoodbye()
        } catch (e: Exception) {
            Log.w(TAG, "goodbye failed", e)
        }
        session?.disconnect()
    }

    /** Stop listening and decoding; the app is going away. */
    fun stop() {
        running = false
        try {
            server?.close()
        } catch (e: IOException) {
            Log.w(TAG, "closing the server socket failed", e)
        }
        wifi?.stop()
        wifi = null
        session?.disconnect()
        acceptThread?.join(THREAD_JOIN_MS)
        receiveThread?.join(THREAD_JOIN_MS)
        decoder?.release()
        decoder = null
    }

    /**
     * Forward a touch or hover event to the host.
     *
     * Returns true while streaming so the event is consumed here instead of
     * also being interpreted by the system; with no session it returns false
     * and the UI keeps the event.
     */
    fun sendInput(event: MotionEvent, width: Int, height: Int): Boolean {
        val session = session ?: return false
        when (event.actionMasked) {
            MotionEvent.ACTION_HOVER_ENTER,
            MotionEvent.ACTION_HOVER_MOVE,
            MotionEvent.ACTION_HOVER_EXIT,
            -> InputSender.sendHover(session, event, width, height)

            else -> InputSender.send(session, event, width, height)
        }
        return true
    }

    /** Give the decoder a surface to render into. */
    fun attachSurface(holder: SurfaceHolder) {
        decoder?.release()
        decoder = VideoDecoder(holder.surface)
        decoder?.configure(nativeMode.width.toInt(), nativeMode.height.toInt())
    }

    /** The surface is gone; stop decoding into it. */
    fun detachSurface() {
        decoder?.release()
        decoder = null
    }

    private fun acceptLoop() {
        while (running) {
            val socket = try {
                server?.accept()
            } catch (e: IOException) {
                Log.i(TAG, "accept failed: ${e.message}")
                null
            } ?: break
            handleLocalSocket(socket)
        }
    }

    private fun handleLocalSocket(socket: LocalSocket) {
        // Rust gets its own descriptor; detachFd() transfers ownership so the
        // ParcelFileDescriptor cannot close it behind our back.
        val fd = try {
            ParcelFileDescriptor.dup(socket.fileDescriptor).detachFd()
        } catch (e: IOException) {
            reportError("Could not duplicate the socket", e)
            return
        } finally {
            // The duplicate keeps the connection alive, so the Kotlin socket
            // can be closed immediately.
            try {
                socket.close()
            } catch (e: IOException) {
                Log.w(TAG, "closing the accepted socket failed", e)
            }
        }
        handleConnection(fd)
    }

    /**
     * Run the handshake for one accepted descriptor (ADB or Wi-Fi).
     *
     * Synchronized and single-session: the two accept threads (ADB and Wi-Fi)
     * must not interleave handshakes, and a second tablet cannot replace a live
     * session by arriving later.
     */
    @Synchronized
    private fun handleConnection(fd: Int) {
        if (!running) {
            closeFd(fd)
            return
        }
        if (session != null || pending != null) {
            Log.i(TAG, "rejecting a second connection while busy")
            closeFd(fd)
            return
        }

        val pairing = expectPairing || identity.trustedHostKey() == null
        try {
            if (pairing) {
                expectPairing = false
                val pending = identity.pair(fd, LinkRole.RESPONDER)
                this.pending = pending
                state.value = LinkState(
                    status = "Pairing with ${pending.peerName()}",
                    pairingCode = pending.code(),
                )
            } else {
                startSession(identity.reconnect(fd, LinkRole.RESPONDER))
            }
        } catch (e: Exception) {
            if (pairing) {
                reportError("Pairing failed", e)
            } else {
                // The usual cause of a failing IK handshake is a host key this
                // tablet has never stored (reinstalled host, new data dir).
                // Noise gives no reason the user could act on, so point at the
                // re-pair button instead of showing the raw error.
                Log.w(TAG, "reconnect failed", e)
                state.value = LinkState(
                    status = "Host not trusted",
                    detail = "Tap Pair new host, then pair again from the computer",
                )
            }
        }
    }

    private fun closeFd(fd: Int) {
        try {
            ParcelFileDescriptor.adoptFd(fd).close()
        } catch (e: IOException) {
            Log.w(TAG, "closing an unused connection failed", e)
        }
    }

    private fun startSession(session: TabletSession) {
        this.session = session
        state.value = LinkState(
            status = "Connected to ${session.peerName()}",
            detail = "Host app ${session.peerAppVersion()}",
            streaming = true,
        )
        receiveThread = thread(name = "libretab-receive") { receiveLoop(session) }
    }

    private fun receiveLoop(session: TabletSession) {
        while (true) {
            val event = try {
                session.recvEvent()
            } catch (e: Exception) {
                reportError("Receive failed", e)
                break
            }
            when (event) {
                is SessionEvent.Video -> decoder?.decode(event.data, event.ptsUs.toLong())
                is SessionEvent.SetMode -> decoder?.configure(
                    event.mode.width.toInt(),
                    event.mode.height.toInt(),
                )
                is SessionEvent.Pong -> Unit
                is SessionEvent.Goodbye, is SessionEvent.EndOfStream -> break
            }
        }
        session.disconnect()
        this.session = null
        state.value = LinkState(status = "Disconnected")
    }

    private fun reportError(message: String, error: Throwable) {
        Log.e(TAG, message, error)
        state.value = state.value.copy(status = message, detail = error.message)
    }

    private companion object {
        const val TAG = "LibreTab"
        const val SOCKET_NAME = "libretab"
        const val THREAD_JOIN_MS = 2_000L
    }
}

/** Modes to advertise, derived from the current display metrics. */
private fun tabletModes(context: Context): List<DisplayMode> {
    val metrics = context.resources.displayMetrics
    return buildModeList(metrics.widthPixels, metrics.heightPixels)
}

/** True when the device advertises a low-latency H.264 decoder. */
private fun probeLowLatencyDecoder(mode: DisplayMode): Boolean {
    val format = MediaFormat.createVideoFormat(
        MediaFormat.MIMETYPE_VIDEO_AVC,
        mode.width.toInt(),
        mode.height.toInt(),
    )
    return try {
        val codecs = MediaCodecList(MediaCodecList.ALL_CODECS)
        val name = codecs.findDecoderForFormat(format) ?: return false
        val info = codecs.codecInfos.first { it.name == name }
        info
            .getCapabilitiesForType(MediaFormat.MIMETYPE_VIDEO_AVC)
            .isFeatureSupported(android.media.MediaCodecInfo.CodecCapabilities.FEATURE_LowLatency)
    } catch (e: Exception) {
        Log.w("LibreTab", "could not probe decoder capabilities", e)
        false
    }
}
