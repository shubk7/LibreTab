package sh.libretab.app

import android.util.Log
import android.view.MotionEvent
import android.view.View

/**
 * Spike-only touch/pen logger (spikes/s10-spen).
 *
 * Not part of the product: copy into the app, attach it to the video
 * `SurfaceView` and remove it after the spike. Its job is to answer what a
 * `MotionEvent` actually carries on this tablet before the input wire format
 * is fixed (docs/PROTOCOL.md, "Input mapping").
 *
 * Attach with, inside the `AndroidView` factory in MainActivity:
 *
 *     SurfaceView(context).apply { setOnTouchListener(TouchLogger()) }
 */
class TouchLogger : View.OnTouchListener {
    private var moves = 0
    private var count = 0
    private var maxPressure = 0f
    private var tiltMin = Float.MAX_VALUE
    private var tiltMax = -Float.MAX_VALUE
    private var lastSummaryMs = 0L

    override fun onTouch(view: View, event: MotionEvent): Boolean {
        val action = MotionEvent.actionToString(event.actionMasked)
        val logEveryMove = moves++ % 20 == 0
        count++
        maxPressure = maxOf(maxPressure, event.pressure)
        val tilt = event.getAxisValue(MotionEvent.AXIS_TILT)
        if (tilt != 0f) {
            tiltMin = minOf(tiltMin, tilt)
            tiltMax = maxOf(tiltMax, tilt)
        }
        if (action != "ACTION_MOVE" || logEveryMove) {
            Log.i(
                TAG,
                "action=$action tool=${toolName(event)} pointers=${event.pointerCount}" +
                    " source=0x${event.source.toString(16)} buttons=0x${event.buttonState.toString(16)}" +
                    " meta=0x${event.metaState.toString(16)}" +
                    " x=${fmt(event.x)} y=${fmt(event.y)}" +
                    " rawX=${fmt(event.rawX)} rawY=${fmt(event.rawY)}" +
                    " pressure=${fmt(event.pressure)} size=${fmt(event.size)}" +
                    " tilt=${fmt(tilt)} orientation=${fmt(event.getAxisValue(MotionEvent.AXIS_ORIENTATION))}" +
                    " distance=${fmt(event.getAxisValue(MotionEvent.AXIS_DISTANCE))}" +
                    " toolMajor=${fmt(event.getAxisValue(MotionEvent.AXIS_TOOL_MAJOR))}" +
                    " history=${event.historySize}" +
                    " device=${event.device?.name}" +
                    " dtDownUs=${(event.eventTime - event.downTime) * 1000}",
            )
        }
        val now = event.eventTime
        if (lastSummaryMs == 0L) lastSummaryMs = now
        if (now - lastSummaryMs >= 1_000) {
            Log.i(
                TAG,
                "summary events/s=$count pressureMax=${fmt(maxPressure)}" +
                    " tiltRange=${fmt(tiltMin)}..${fmt(tiltMax)}",
            )
            lastSummaryMs = now
            count = 0
            maxPressure = 0f
            tiltMin = Float.MAX_VALUE
            tiltMax = -Float.MAX_VALUE
        }
        // Consume the event for the spike; the product will forward it instead.
        return true
    }

    private fun toolName(event: MotionEvent): String = when (event.getToolType(0)) {
        MotionEvent.TOOL_TYPE_FINGER -> "finger"
        MotionEvent.TOOL_TYPE_STYLUS -> "stylus"
        MotionEvent.TOOL_TYPE_MOUSE -> "mouse"
        MotionEvent.TOOL_TYPE_ERASER -> "eraser"
        else -> "other(${event.getToolType(0)})"
    }

    private fun fmt(value: Float): String = String.format("%.3f", value)

    private companion object {
        const val TAG = "LibreTabSpike"
    }
}
