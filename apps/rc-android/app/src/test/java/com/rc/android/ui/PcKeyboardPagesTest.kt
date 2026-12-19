package com.rc.android.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class PcKeyboardPagesTest {
    private val pages = pcKeyPages(macHost = false)

    @Test
    fun everyRowIsTenKeyWidths() {
        assertEquals(2, pages.size)
        for (page in pages) {
            assertEquals(4, page.size)
            for (row in page) {
                assertEquals(10f, row.sumOf { it.w.toDouble() }.toFloat(), 0.001f)
            }
        }
    }

    @Test
    fun typingPageHoldsDigitsLettersAndTheBigKeys() {
        val typing = pages[0].flatten()
        val scans = typing.map { it.scan }
        assertEquals("1234567890".map { charToScan(it) }, scans.take(10))
        assertEquals("qwertyuiopasdfghjklzxcvbnm".map { charToScan(it) }, typing.filter { it.isLetter }.map { it.scan })
        assertTrue(Scan.BACKSPACE in scans)
        assertTrue(Scan.SPACE in scans)
        assertTrue(Scan.ENTER in scans)
        assertTrue(typing.none { it.mod || it.caps })
        // Digits show the real US shift symbols (the old six-row keyboard was off by one here).
        assertEquals("!@#$%^&*()".map { it.toString() }, typing.take(10).map { it.shiftLabel })
    }

    @Test
    fun bothPagesTogetherHoldEveryKeyExactlyOnce() {
        val scans = pages.flatten().flatten().map { it.scan } + pcModifierRow(macHost = false).map { it.scan }
        assertEquals(scans.size, scans.distinct().size)
        val expected = buildSet {
            add(Scan.ESC)
            for (n in 1..12) add(Scan.f(n))
            for (ch in "`1234567890-=qwertyuiop[]\\asdfghjkl;'zxcvbnm,./ ") add(charToScan(ch))
            addAll(
                listOf(
                    Scan.TAB, Scan.CAPS, Scan.BACKSPACE, Scan.ENTER, Scan.SPACE,
                    Scan.CTRL, Scan.SHIFT, Scan.ALT, Scan.WIN,
                    Scan.INSERT, Scan.DELETE, Scan.HOME, Scan.END, Scan.PGUP, Scan.PGDN,
                    Scan.LEFT, Scan.UP, Scan.DOWN, Scan.RIGHT,
                ),
            )
        }
        assertEquals(expected, scans.toSet())
    }

    @Test
    fun swipePastThresholdSwitchesPageAndTapsDoNot() {
        assertEquals(0, swipePageStep(30f, 0f, 40f))
        assertEquals(0, swipePageStep(0f, 80f, 40f))
        assertEquals(0, swipePageStep(50f, 60f, 40f))
        assertEquals(1, swipePageStep(-50f, 5f, 40f))
        assertEquals(-1, swipePageStep(50f, -5f, 40f))
    }
}
