package sh.libretab.app

import android.media.MediaCodec
import android.media.MediaFormat
import android.util.Log
import android.view.Surface
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import kotlin.concurrent.thread

/**
 * Low-latency H.264 decoder rendering into a `SurfaceView`'s `Surface`.
 *
 * One instance per surface. Input is Annex-B access units exactly as the host
 * sends them; SPS/PPS arrive in-band with the IDR frames, so no `csd-0`/
 * `csd-1` buffers are needed. If the host ever switches to length-prefixed
 * (avcC) output, this is the one place that has to change.
 *
 * Input is queued on the session's receive thread, output is drained on its
 * own thread (S3): draining only when a new input arrived added up to a frame
 * of avoidable latency. Latency beats completeness: if the decoder does not
 * accept input immediately, the frame is dropped rather than queued.
 */
class VideoDecoder(private val surface: Surface) {
    private var codec: MediaCodec? = null
    private var width = 0
    private var height = 0

    @Volatile private var outputRunning = false
    private var outputThread: Thread? = null

    // Decode-time instrumentation (spike S3). Keyed by presentation timestamp,
    // which the host sets and MediaCodec echoes back on the output side. These
    // are touched by both threads, hence the concurrent/atomic types.
    private val queuedAt = ConcurrentHashMap<Long, Long>()
    private val queued = AtomicLong()
    private val rendered = AtomicLong()
    private val dropped = AtomicLong()
    private val latencyTotalUs = AtomicLong()
    private val windowStartNs = AtomicLong(System.nanoTime())

    /** (Re)configure for a mode, releasing the previous codec instance. */
    fun configure(width: Int, height: Int) {
        if (codec != null && this.width == width && this.height == height) return
        release()
        val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, width, height)
        // API 30+: ask for the low-latency decode path explicitly.
        format.setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
        val codec = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
        codec.configure(format, surface, null, 0)
        codec.setVideoScalingMode(MediaCodec.VIDEO_SCALING_MODE_SCALE_TO_FIT)
        codec.start()
        this.codec = codec
        this.width = width
        this.height = height
        outputRunning = true
        outputThread = thread(name = "libretab-decode-out") { outputLoop(codec) }
        Log.i(TAG, "decoder configured for ${width}x$height")
    }

    /** Offer one access unit to the decoder. Called on the receive thread. */
    fun decode(data: ByteArray, ptsUs: Long) {
        val codec = codec ?: return
        val index = codec.dequeueInputBuffer(INPUT_TIMEOUT_US)
        if (index < 0) {
            // Decoder is behind; dropping is cheaper than adding latency.
            dropped.incrementAndGet()
            return
        }
        val buffer = codec.getInputBuffer(index) ?: return
        buffer.clear()
        buffer.put(data)
        queuedAt[ptsUs] = System.nanoTime()
        queued.incrementAndGet()
        codec.queueInputBuffer(index, 0, data.size, ptsUs, 0)
    }

    /** Stop the output thread, then release the codec and its buffers. */
    fun release() {
        outputRunning = false
        outputThread?.join(OUTPUT_JOIN_MS)
        outputThread = null
        codec?.let {
            try {
                it.stop()
            } catch (e: IllegalStateException) {
                Log.w(TAG, "decoder stop failed", e)
            }
            it.release()
        }
        codec = null
        width = 0
        height = 0
    }

    private fun outputLoop(codec: MediaCodec) {
        val info = MediaCodec.BufferInfo()
        while (outputRunning) {
            val index = try {
                codec.dequeueOutputBuffer(info, OUTPUT_TIMEOUT_US)
            } catch (e: IllegalStateException) {
                // The codec is being released on another thread.
                return
            }
            when {
                index >= 0 -> {
                    // `true` renders to the surface; we never read pixels back.
                    codec.releaseOutputBuffer(index, true)
                    noteRendered(info.presentationTimeUs)
                }
                index == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED -> {
                    Log.i(TAG, "decoder output format changed: ${codec.outputFormat}")
                }
                else -> Unit
            }
        }
    }

    private fun noteRendered(ptsUs: Long) {
        val count = rendered.incrementAndGet()
        queuedAt.remove(ptsUs)?.let { queuedNs ->
            latencyTotalUs.addAndGet((System.nanoTime() - queuedNs) / 1_000L)
        }
        if (count % STATS_WINDOW_FRAMES == 0L) {
            val elapsedMs = (System.nanoTime() - windowStartNs.get()) / 1_000_000L
            val fps = if (elapsedMs > 0) STATS_WINDOW_FRAMES * 1_000.0 / elapsedMs else 0.0
            val avgMs = latencyTotalUs.getAndSet(0) / 1_000.0 / STATS_WINDOW_FRAMES
            Log.i(
                TAG,
                "decode: %.1f fps, avg input->output %.1f ms, %d queued, %d dropped".format(
                    fps,
                    avgMs,
                    queued.get(),
                    dropped.get(),
                ),
            )
            windowStartNs.set(System.nanoTime())
        }
    }

    private companion object {
        const val TAG = "LibreTabDecoder"
        const val INPUT_TIMEOUT_US = 0L
        const val OUTPUT_TIMEOUT_US = 10_000L
        const val OUTPUT_JOIN_MS = 1_000L
        const val STATS_WINDOW_FRAMES = 60L
    }
}
