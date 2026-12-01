package sh.libretab.app

import uniffi.libretab_android.DisplayMode

/** Largest mode dimension EDID 1.4 detailed timings can carry. */
private const val MAX_DIMENSION = 4095

/** Refresh the app advertises; tablets we target are 60 Hz panels. */
private const val DEFAULT_REFRESH_MHZ = 60_000u

/**
 * Build the mode list the tablet advertises to the host.
 *
 * The panel's native resolution comes first because the host uses it as the
 * preferred EDID mode. The app is used in landscape, so the long edge is the
 * width regardless of the current orientation. Fallbacks are deduplicated so a
 * 1920x1080 panel does not advertise its own resolution twice.
 */
fun buildModeList(widthPixels: Int, heightPixels: Int): List<DisplayMode> {
    val longEdge = maxOf(widthPixels, heightPixels).coerceIn(1, MAX_DIMENSION)
    val shortEdge = minOf(widthPixels, heightPixels).coerceIn(1, MAX_DIMENSION)
    val native = DisplayMode(
        width = longEdge.toUShort(),
        height = shortEdge.toUShort(),
        refreshMhz = DEFAULT_REFRESH_MHZ,
    )
    val fallbacks = listOf(
        DisplayMode(width = 1920u, height = 1080u, refreshMhz = DEFAULT_REFRESH_MHZ),
        DisplayMode(width = 1280u, height = 800u, refreshMhz = DEFAULT_REFRESH_MHZ),
    )
    return (listOf(native) + fallbacks).distinctBy { it.width to it.height }
}
