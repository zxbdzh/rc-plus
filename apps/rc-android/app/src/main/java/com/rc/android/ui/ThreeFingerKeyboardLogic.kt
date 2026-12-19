package com.rc.android.ui

internal enum class ThreeFingerKeyboardAction { ToggleBar, OpenBarAndDirectIme, NoOp }

internal fun resolveThreeFingerKeyboardAction(
    autoImeEnabled: Boolean,
    inputBarOpen: Boolean,
    morphImeMode: MorphImeMode,
    imeVisible: Boolean,
    imeTargetVisible: Boolean,
): ThreeFingerKeyboardAction = when {
    !autoImeEnabled -> ThreeFingerKeyboardAction.ToggleBar
    inputBarOpen && morphImeMode == MorphImeMode.Direct && (imeVisible || imeTargetVisible) ->
        ThreeFingerKeyboardAction.NoOp
    else -> ThreeFingerKeyboardAction.OpenBarAndDirectIme
}

/**
 * Mode the bar opens in when the user taps ⌨: straight into Direct IME so typing lands on the PC.
 * Only the first-run tutorial still needs the system IME down, so it opens idle (shortcut strip).
 */
internal fun openModeForToggle(tutorialPending: Boolean): MorphImeMode =
    if (tutorialPending) MorphImeMode.None else MorphImeMode.Direct
