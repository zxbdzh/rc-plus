package com.rc.android.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import com.rc.android.state.UnlockAttempt
import com.rc.android.state.UnlockPowerController

internal fun powerActionLabel(action: Int, isEn: Boolean): String = when (action) {
    0 -> if (isEn) "Shut down" else "关机"
    1 -> if (isEn) "Restart" else "重启"
    else -> error("Invalid power action")
}

@Composable
internal fun UnlockPowerDialogs(
    controller: UnlockPowerController,
    deviceName: String,
    authenticate: (UnlockAttempt, ByteArray?) -> Unit,
) {
    val s = RcL10n.current
    val unlock by controller.unlockPrompt.collectAsState()
    val power by controller.powerConfirmation.collectAsState()
    unlock?.let { attempt ->
        var entry by remember(attempt) { mutableStateOf("") }
        var rememberPassword by remember(attempt) { mutableStateOf(attempt.remember) }
        val forget = attempt.remember && !rememberPassword
        AlertDialog(
            onDismissRequest = { controller.cancel(attempt) },
            title = { Text(if (s.isEn) "Unlock $deviceName" else "解锁 $deviceName",
                maxLines = 2, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis) },
            text = {
                Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (attempt.accountName.isNotEmpty()) Text("Windows · " + attempt.accountName)
                    attempt.retryHint?.let { Text(it) }
                    if (attempt.saved) {
                        Text(if (s.isEn) "Use the saved password for this account?" else "确认用本机保存的密码解锁这个账号？")
                    } else WindowsPassword(entry) { entry = it }
                    if (attempt.canRemember) RememberWindows(rememberPassword) { rememberPassword = it }
                    if (forget) Text(if (s.isEn) "This removes the saved password without unlocking." else "这会忘记本机密码，不会发起解锁。")
                }
            },
            confirmButton = {
                TextButton(enabled = entry.isNotEmpty() || attempt.saved, onClick = {
                    if (forget) controller.forgetPassword(attempt) else {
                        attempt.saveOnAccept = rememberPassword
                        authenticate(attempt, entry.takeIf { it.isNotEmpty() }?.toByteArray())
                    }
                    entry = ""
                }) { Text(when {
                    forget -> if (s.isEn) "Confirm removal" else "确认忘记"
                    else -> if (s.isEn) "Verify on phone" else "验证手机身份"
                }) }
            },
            dismissButton = {
                TextButton(onClick = { controller.cancel(attempt) }) {
                    Text(if (attempt.saved && attempt.canRemember) (if (s.isEn) "Wrong account" else "不是这个账号") else s.cancel)
                }
            },
            properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn),
        )
    }
    power?.let { confirmation ->
        val label = powerActionLabel(confirmation.action, s.isEn)
        AlertDialog(
            onDismissRequest = controller::dismissPower,
            title = { Text(if (s.isEn) "$label $deviceName?" else "确认${label} $deviceName？") },
            confirmButton = { TextButton(onClick = { controller.confirmPower(confirmation) }) { Text(label) } },
            dismissButton = { TextButton(onClick = controller::dismissPower) { Text(s.cancel) } },
        )
    }
}
