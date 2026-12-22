package com.rc.android.model

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionPhaseTest {
    @Test fun windowProjectionNeverInheritsInput() {
        val watch = RcUiState(watchOnly = true)
        assertFalse(watch.canUseKeyboardMouse)
        assertFalse(watch.copy(requestingInput = true).canUseKeyboardMouse)
        val granted = watch.copy(inputGranted = true)
        assertTrue(granted.canUseKeyboardMouse)
        val window = RunningWindowItem(1L, "id", "app", "App", "Window")
        assertFalse(granted.copy(projectedWindow = window).canUseKeyboardMouse)
        assertTrue(RcUiState().canUseKeyboardMouse)
    }
    @Test fun watchGrantsDoNotFollowANewConnection() {
        val reset = RcUiState(watchOnly = true, sessionActions = true, inputGranted = true,
            requestingInput = true).withoutSession()
        assertFalse(reset.watchOnly || reset.inputGranted || reset.requestingInput || reset.sessionActions)
    }
    @Test fun newSessionMustRenegotiateChroma() {
        val reset = RcUiState(decoder444 = true, host444 = true, active444 = true).withoutSession()
        assertFalse(reset.decoder444 || reset.host444 || reset.active444)
    }
    @Test fun backCancelsAWaitAtOnce() {
        assertTrue(SessionPhase.Connecting.backLeavesAtOnce())
        assertTrue(SessionPhase.WaitingConsent.backLeavesAtOnce())
        assertTrue(SessionPhase.Error.backLeavesAtOnce())
        assertTrue(SessionPhase.Disconnected.backLeavesAtOnce())
        assertTrue(SessionPhase.Idle.backLeavesAtOnce())
    }

    @Test fun backAsksTwiceBeforeCuttingALiveSession() {
        assertFalse(SessionPhase.Connected.backLeavesAtOnce())
        assertFalse(SessionPhase.Paused.backLeavesAtOnce())
    }
}
