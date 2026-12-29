package io.github.andyjsmith.slipstream

import org.junit.Assert.assertEquals
import org.junit.Test

class ShapeTest {
    @Test
    fun desktopsFitTheDevice() {
        // A phone, however it is held.
        assertEquals(Shape(2400, 1080, 200), shapeFor(1080, 2400, 2.625f, Sizes.Automatic))
        assertEquals(Shape(2400, 1080, 200), shapeFor(2400, 1080, 2.625f, Sizes.Automatic))
        assertEquals(Shape(2400, 1080, 150), shapeFor(1080, 2400, 2.625f, Sizes.Small))
        // More pixels than are worth decoding.
        assertEquals(Shape(2560, 1152, 200), shapeFor(3200, 1440, 4f, Sizes.Automatic))
        // A tablet, and one with few pixels.
        assertEquals(Shape(2560, 1600, 200), shapeFor(2560, 1600, 2f, Sizes.Automatic))
        assertEquals(Shape(1280, 800, 100), shapeFor(1280, 800, 1.5f, Sizes.Small))
    }
}
