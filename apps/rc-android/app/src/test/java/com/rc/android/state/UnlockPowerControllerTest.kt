package com.rc.android.state

import org.junit.Assert.*
import org.junit.Test

class UnlockPowerControllerTest {
    private fun offer(id: Int) = UnlockAttempt(
        7L, "test-pc", ByteArray(32) { id.toByte() }, ByteArray(32), byteArrayOf(1), ByteArray(32),
        expiresAt = 300_000L,
    )

    @Test
    fun retryArrivingBeforeFailureSurvivesOnceAndOldSecretIsCleared() {
        val pending = PendingActions()
        val input = byteArrayOf(42)
        val previous = offer(1).apply { submitted = true; secret = input }
        val next = offer(2)
        pending.unlock = previous
        assertTrue(pending.defer(next))
        assertTrue(pending.defer(offer(1)))
        assertSame(previous, pending.unlock)
        assertFalse(previous.matches(8, previous.nonce))
        assertFalse(previous.matches(7, next.nonce))
        assertTrue(previous.matches(7, previous.nonce))
        assertSame(next, pending.clearUnlock())
        assertNull(previous.secret)
        assertArrayEquals(byteArrayOf(0), input)
        assertNull(pending.clearUnlock())
        assertFalse(pending.defer(offer(3)))
    }

    @Test
    fun receiptDoesNotHideLaterRefusalOrMatchAnotherSession() {
        val pending = PendingActions()
        pending.power = 7L to 9
        assertTrue(pending.powerReply(7, 9, true))
        assertFalse(pending.powerReply(8, 9, false))
        assertFalse(pending.powerReply(7, 10, false))
        assertTrue(pending.powerReply(7, 9, false))
        assertNull(pending.power)
        assertFalse(pending.powerReply(7, 9, false))
    }
}
