package com.rc.android.state

import com.rc.android.ui.UnlockSettingsForm
import org.junit.Assert.*
import org.junit.Test

class UnlockPowerControllerTest {
    @Test
    fun newPresetCannotForgetAndSwitchingAccountsClearsInput() {
        val saved = UnlockRecord("account", "owner", true)
        val form = UnlockSettingsForm(listOf(saved))
        form.select(UnlockRecord(UNBOUND, "", false))
        assertFalse(form.checked)
        assertFalse(form.forgetting)
        assertFalse(form.canConfirm)
        form.checked = true
        assertFalse(form.canConfirm)
        form.entry = "test"
        assertTrue(form.canConfirm)
        form.select(saved)
        assertTrue(form.entry.isEmpty())
        assertTrue(form.checked)
        assertFalse(form.canConfirm)
        form.checked = false
        assertTrue(form.forgetting)
        assertTrue(form.canConfirm)
    }
    private fun offer(id: Int, denied: Boolean = false) = UnlockAttempt(
        7L, "test-pc", ByteArray(32) { id.toByte() }, ByteArray(32), byteArrayOf(1), ByteArray(32),
        expiresAt = 300_000L, denied = denied,
    )

    @Test
    fun automaticUnlockConsumesOnlyTheInitialForegroundConnection() {
        val initial = UnlockAttempt(7, "pc", ByteArray(32), ByteArray(32), byteArrayOf(1), ByteArray(32),
            expiresAt = 300_000, accountName = "owner", initial = true)
        fun arm() = UnlockIntent(7, "pc", 10)
        val once = arm()
        assertTrue(once.take(initial, 20, true))
        assertFalse(once.take(initial, 21, true))
        assertFalse(arm().take(initial, 15_011, true))
        val background = arm()
        assertFalse(background.take(initial, 100, false))
        assertFalse(background.take(initial, 101, true))
        assertFalse(UnlockIntent(8, "pc", 10).take(initial, 11, true))
        assertFalse(UnlockIntent(7, "other", 10).take(initial, 11, true))
        assertFalse(UnlockIntent(7, "test-pc", 10).take(offer(1), 11, true))
    }

    @Test
    fun reconnectBeforeFirstOfferCannotReuseTheClick() {
        val initial = UnlockAttempt(7, "pc", ByteArray(32), ByteArray(32), byteArrayOf(1), ByteArray(32),
            expiresAt = 300_000, accountName = "owner", initial = true)
        val click = UnlockIntent(7, "pc", 10)
        click.onConnecting()
        click.onConnecting()
        assertFalse(click.take(initial, 30, true))
        val nextClick = UnlockIntent(7, "pc", 40)
        nextClick.onConnecting()
        assertTrue(nextClick.take(initial, 45, true))
    }

    @Test
    fun onlyAnEnabledMatchingAccountCanAutoUnlock() {
        val attempt = offer(1).apply { canRemember = true }
        val matching = UnlockRecord(attempt.credentialKey, "owner", true)
        val preset = UnlockRecord(UNBOUND, "", false)
        assertFalse(attempt.selectSaved(emptyList(), true))
        assertTrue(attempt.saved)
        assertFalse(attempt.remember)
        assertFalse(attempt.selectSaved(listOf(matching.copy(key = "different")), false))
        assertFalse(attempt.saved)
        assertFalse(attempt.selectSaved(listOf(preset), false))
        assertEquals(UNBOUND, attempt.source)
        assertFalse(attempt.selectSaved(listOf(preset, matching.copy(active = false)), false))
        assertEquals(matching.key, attempt.source)
        assertTrue(attempt.selectSaved(listOf(preset, matching), false))
        attempt.canRemember = false
        assertFalse(attempt.selectSaved(listOf(matching), false))
        assertFalse(attempt.selectSaved(listOf(preset), false))
        assertFalse(attempt.saved)
    }

    @Test
    fun editsInvalidateOnlyRepliesThatCouldUndoTheChange() {
        val current = offer(1).apply { source = UNBOUND; remember = true }
        assertTrue(current.affectedByEdit("test-pc", UNBOUND))
        assertTrue(current.affectedByEdit("test-pc", current.credentialKey))
        assertFalse(current.affectedByEdit("other-pc", UNBOUND))
        assertFalse(current.affectedByEdit("test-pc", "other-account"))
        current.source = current.credentialKey
        assertFalse(current.affectedByEdit("test-pc", null))
        current.remember = false
        assertTrue(current.affectedByEdit("other-pc", null))
    }

    @Test
    fun revokedAccessCannotWaitBehindAnOutstandingReply() {
        val pending = PendingActions()
        pending.unlock = offer(1).apply { submitted = true }
        assertTrue(pending.defer(offer(2)))
        val revoked = offer(3, denied = true)
        assertFalse(pending.defer(revoked))
        assertFalse(revoked.selectSaved(listOf(UnlockRecord(revoked.credentialKey, "owner", true)), true))
        assertFalse(revoked.saved)
    }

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
