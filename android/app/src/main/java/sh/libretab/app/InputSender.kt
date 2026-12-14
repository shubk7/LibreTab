package sh.libretab.app

import android.view.MotionEvent
import uniffi.libretab_android.InputPhase
import uniffi.libretab_android.PenInputSample
import uniffi.libretab_android.TabletSession
import uniffi.libretab_android.TouchInputPoint

/**
 * Turns Android `MotionEvent`s into protocol input frames.
 *
 * The video is decoded at the tablet's native mode and the surface fills the
 * window, so a view coordinate divided by the view size is the normalized
 * position the host expects. That assumption breaks the day the surface gets
 * letterboxed; the division is in one place so it is easy to fix.
 *
 * Pen samples are sent with their historical samples: the digitizer batches
 * 4-8 positions per `MotionEvent`, and forwarding only the current one would
 * throw away most of a stroke (spikes/s10-spen).
 *
 * This runs on the UI thread, like every touch handler. Sending is a single
 * small socket write; the receive/decode path is on its own thread (ADR-0010).
 */
internal object InputSender {
    /** Forward one event; returns quietly on unknown actions. */
    fun send(session: TabletSession, event: MotionEvent, width: Int, height: Int) {
        if (width <= 0 || height <= 0) return
        val phase = when (event.actionMasked) {
            MotionEvent.ACTION_DOWN,
            MotionEvent.ACTION_POINTER_DOWN,
            -> InputPhase.DOWN

            MotionEvent.ACTION_MOVE -> InputPhase.MOVE
            MotionEvent.ACTION_UP,
            MotionEvent.ACTION_POINTER_UP,
            -> InputPhase.UP

            MotionEvent.ACTION_CANCEL -> InputPhase.CANCEL
            else -> return
        }
        when (event.getToolType(0)) {
            MotionEvent.TOOL_TYPE_STYLUS,
            MotionEvent.TOOL_TYPE_ERASER,
            -> sendPen(session, event, phase, width, height)

            else -> sendTouch(session, event, phase, width, height)
        }
    }

    /** Forward a hover event (the pen is in range but not touching). */
    fun sendHover(session: TabletSession, event: MotionEvent, width: Int, height: Int) {
        if (width <= 0 || height <= 0) return
        val phase = when (event.actionMasked) {
            MotionEvent.ACTION_HOVER_ENTER,
            MotionEvent.ACTION_HOVER_MOVE,
            -> InputPhase.HOVER

            MotionEvent.ACTION_HOVER_EXIT -> InputPhase.LEAVE
            else -> return
        }
        if (event.getToolType(0) != MotionEvent.TOOL_TYPE_STYLUS &&
            event.getToolType(0) != MotionEvent.TOOL_TYPE_ERASER
        ) {
            return
        }
        try {
            session.sendPen(
                phase,
                penSample(event, null, width, height),
                history(event, width, height),
            )
        } catch (e: Exception) {
            // Input is best-effort: a failed send must never break the stream.
            android.util.Log.w("LibreTab", "hover send failed: ${e.message}")
        }
    }

    private fun sendTouch(
        session: TabletSession,
        event: MotionEvent,
        phase: InputPhase,
        width: Int,
        height: Int,
    ) {
        // For UP Android still lists the pointer that is lifting; the protocol
        // wants the contacts that remain, so the host can release the right one.
        val skip = if (phase == InputPhase.UP) event.actionIndex else -1
        val points = buildList {
            for (index in 0 until event.pointerCount) {
                if (index == skip) continue
                add(
                    TouchInputPoint(
                        id = event.getPointerId(index).toUByte(),
                        x = event.getX(index) / width,
                        y = event.getY(index) / height,
                        pressure = event.getPressure(index),
                        size = event.getSize(index),
                    ),
                )
            }
        }
        try {
            session.sendTouch(phase, points, (event.eventTime * 1_000).toULong())
        } catch (e: Exception) {
            android.util.Log.w("LibreTab", "touch send failed: ${e.message}")
        }
    }

    private fun sendPen(
        session: TabletSession,
        event: MotionEvent,
        phase: InputPhase,
        width: Int,
        height: Int,
    ) {
        try {
            session.sendPen(
                phase,
                penSample(event, null, width, height),
                history(event, width, height),
            )
        } catch (e: Exception) {
            android.util.Log.w("LibreTab", "pen send failed: ${e.message}")
        }
    }

    private fun history(event: MotionEvent, width: Int, height: Int): List<PenInputSample> =
        buildList {
            for (index in 0 until event.historySize) {
                add(penSample(event, index, width, height))
            }
        }

    /**
     * One pen position. `history` is `null` for the current sample, otherwise
     * the historical index.
     */
    private fun penSample(
        event: MotionEvent,
        history: Int?,
        width: Int,
        height: Int,
    ): PenInputSample {
        val x = if (history == null) event.x else event.getHistoricalX(0, history)
        val y = if (history == null) event.y else event.getHistoricalY(0, history)
        val pressure = if (history == null) {
            event.pressure
        } else {
            event.getHistoricalPressure(0, history)
        }
        val time = if (history == null) event.eventTime else event.getHistoricalEventTime(history)
        val tilt = if (history == null) {
            event.getAxisValue(MotionEvent.AXIS_TILT)
        } else {
            event.getHistoricalAxisValue(MotionEvent.AXIS_TILT, 0, history)
        }
        val orientation = if (history == null) {
            event.getAxisValue(MotionEvent.AXIS_ORIENTATION)
        } else {
            event.getHistoricalAxisValue(MotionEvent.AXIS_ORIENTATION, 0, history)
        }
        val distance = if (history == null) {
            event.getAxisValue(MotionEvent.AXIS_DISTANCE)
        } else {
            event.getHistoricalAxisValue(MotionEvent.AXIS_DISTANCE, 0, history)
        }
        var buttons = 0
        if (event.buttonState and MotionEvent.BUTTON_STYLUS_PRIMARY != 0) buttons = buttons or 0b01
        if (event.buttonState and MotionEvent.BUTTON_STYLUS_SECONDARY != 0) buttons = buttons or 0b10
        return PenInputSample(
            x = x / width,
            y = y / height,
            pressure = pressure,
            tilt = tilt,
            orientation = orientation,
            distance = distance.toInt().coerceIn(0, 65_535).toUShort(),
            buttons = buttons.toUByte(),
            eraser = event.getToolType(0) == MotionEvent.TOOL_TYPE_ERASER,
            eventUs = (time * 1_000).toULong(),
        )
    }
}
