package com.rc.android.ui

internal enum class ThreeFingerKeyboardAction { OpenBarOnly, OpenBarAndDirectIme, CloseBar }

internal fun resolveThreeFingerKeyboardAction(
    autoImeEnabled: Boolean,
    inputBarOpen: Boolean,
): ThreeFingerKeyboardAction = when {
    inputBarOpen -> ThreeFingerKeyboardAction.CloseBar
    autoImeEnabled -> ThreeFingerKeyboardAction.OpenBarAndDirectIme
    else -> ThreeFingerKeyboardAction.OpenBarOnly
}

/**
 * Mode the bar opens in when the user taps ⌨: straight into Direct IME so typing lands on the PC.
 * Only the first-run tutorial still needs the system IME down, so it opens idle (shortcut strip).
 */
internal fun openModeForToggle(tutorialPending: Boolean): MorphImeMode =
    if (tutorialPending) MorphImeMode.None else MorphImeMode.Direct

/**
 * Returns 0ms for normal user-initiated IME dismiss (so the top capsule closes in lockstep
 * with frame 0 of the system IME hide animation), or the remaining suppression window when
 * we are mid-way through an intentional Direct <-> Draft focus handoff.
 */
internal fun imeDismissDelayMs(nowMs: Long, suppressUntilMs: Long): Long =
    (suppressUntilMs - nowMs).coerceAtLeast(0L)
