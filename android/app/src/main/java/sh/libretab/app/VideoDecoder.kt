package sh.libretab.app

import android.media.MediaCodec
import android.media.MediaFormat
import android.util.Log
import android.view.Surface

/**
 * Low-latency H.264 decoder rendering into a `SurfaceView`'s `Surface`.
 *
 * One instance per surface. Input is Annex-B access units exactly as the host
 * sends them; SPS/PPS arrive in-band with the IDR frames, so no `csd-0`/
 * `csd-1` buffers are needed. If the host ever switches to length-prefixed
 * (avcC) output, this is the one place that has to change.
 *
 * Latency beats completeness: if the decoder does not accept input
 * immediately, the frame is dropped rather than queued.
 */
class VideoDecoder(private val surface: Surface) {
    private var codec: MediaCodec? = null
    private var width = 0
    private var height = 0

    // Decode-time instrumentation (spike S3). Keyed by presentation timestamp,
    // which the host sets and MediaCodec echoes back on the output side.
    private val queuedAt = HashMap<Long, Long>()
    private var queued = 0L
    private var rendered = 0L
    private var dropped = 0L
    private var latencyTotalUs = 0L
    private var windowStartNs = System.nanoTime()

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
        Log.i(TAG, "decoder configured for ${width}x$height")
    }

    /** Offer one access unit to the decoder and render whatever is ready. */
    fun decode(data: ByteArray, ptsUs: Long) {
        val codec = codec ?: return
        val index = codec.dequeueInputBuffer(INPUT_TIMEOUT_US)
        if (index < 0) {
            // Decoder is behind; dropping is cheaper than adding latency.
            dropped++
            return
        }
        val buffer = codec.getInputBuffer(index) ?: return
        buffer.clear()
        buffer.put(data)
        queuedAt[ptsUs] = System.nanoTime()
        queued++
        codec.queueInputBuffer(index, 0, data.size, ptsUs, 0)
        drain(codec)
    }

    /** Release the codec and its output buffers. */
    fun release() {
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

    private fun drain(codec: MediaCodec) {
        val info = MediaCodec.BufferInfo()
        while (true) {
            when (val index = codec.dequeueOutputBuffer(info, 0)) {
                MediaCodec.INFO_TRY_AGAIN_LATER -> return
                MediaCodec.INFO_OUTPUT_FORMAT_CHANGED -> {
                    Log.i(TAG, "decoder output format changed: ${codec.outputFormat}")
                }
                else -> {
                    if (index >= 0) {
                        // `true` renders to the surface; we never read pixels back.
                        codec.releaseOutputBuffer(index, true)
                        noteRendered(info.presentationTimeUs)
                    }
                }
            }
        }
    }

    private fun noteRendered(ptsUs: Long) {
        rendered++
        queuedAt.remove(ptsUs)?.let { queuedNs ->
            latencyTotalUs += (System.nanoTime() - queuedNs) / 1_000L
        }
        if (rendered % STATS_WINDOW_FRAMES == 0L) {
            val elapsedMs = (System.nanoTime() - windowStartNs) / 1_000_000L
            val fps = if (elapsedMs > 0) STATS_WINDOW_FRAMES * 1_000.0 / elapsedMs else 0.0
            val avgMs = latencyTotalUs / 1_000.0 / STATS_WINDOW_FRAMES
            Log.i(
                TAG,
                "decode: %.1f fps, avg input->output %.1f ms, %d queued, %d dropped".format(
                    fps,
                    avgMs,
                    queued,
                    dropped,
                ),
            )
            windowStartNs = System.nanoTime()
            latencyTotalUs = 0
        }
    }

    private companion object {
        const val TAG = "LibreTabDecoder"
        const val INPUT_TIMEOUT_US = 0L
        const val STATS_WINDOW_FRAMES = 60L
    }
}
