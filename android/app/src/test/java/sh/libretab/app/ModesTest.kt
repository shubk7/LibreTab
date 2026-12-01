package sh.libretab.app

import org.junit.Assert.assertEquals
import org.junit.Test

class ModesTest {
    @Test
    fun `native resolution is landscape regardless of orientation`() {
        val landscape = buildModeList(widthPixels = 2000, heightPixels = 1200)
        val portrait = buildModeList(widthPixels = 1200, heightPixels = 2000)
        assertEquals(landscape, portrait)
        assertEquals(2000.toUShort(), landscape.first().width)
        assertEquals(1200.toUShort(), landscape.first().height)
    }

    @Test
    fun `fallbacks are appended after the native mode`() {
        val modes = buildModeList(widthPixels = 2000, heightPixels = 1200)
        assertEquals(3, modes.size)
        assertEquals(1920.toUShort(), modes[1].width)
        assertEquals(1280.toUShort(), modes[2].width)
    }

    @Test
    fun `a full hd panel does not advertise its own mode twice`() {
        val modes = buildModeList(widthPixels = 1080, heightPixels = 1920)
        assertEquals(2, modes.size)
        assertEquals(1920.toUShort(), modes.first().width)
        assertEquals(1080.toUShort(), modes.first().height)
    }

    @Test
    fun `degenerate metrics still produce valid modes`() {
        val modes = buildModeList(widthPixels = 0, heightPixels = 0)
        assertEquals(1.toUShort(), modes.first().width)
        assertEquals(1.toUShort(), modes.first().height)
        modes.forEach { mode ->
            assert(mode.width > 0u)
            assert(mode.height > 0u)
            assert(mode.refreshMhz == 60_000u)
        }
    }
}
