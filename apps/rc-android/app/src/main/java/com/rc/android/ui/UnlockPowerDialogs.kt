package com.rc.android.ui

import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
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
        if (attempt.saved && attempt.retryHint == null) {
            LaunchedEffect(attempt) { authenticate(attempt, null) }
        } else {
            var entry by remember(attempt) { mutableStateOf("") }
            val title = if (s.isEn) "Unlock $deviceName" else "解锁 $deviceName"
            AlertDialog(
                onDismissRequest = { controller.cancel(attempt) },
                title = { Text(title) },
                text = {
                    OutlinedTextField(
                        value = entry,
                        onValueChange = { if (it.length <= 1024) entry = it },
                        label = { Text(if (s.isEn) "Windows account password" else "Windows 账号密码") },
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                        visualTransformation = PasswordVisualTransformation(),
                        singleLine = true,
                        supportingText = {
                            attempt.retryHint?.let { Text(it) }
                            if (attempt.saved) Text(if (s.isEn) "Leave blank to use the saved password." else "留空可使用已保存的密码")
                        },
                    )
                },
                confirmButton = {
                    TextButton(
                        enabled = entry.isNotEmpty() || attempt.saved,
                        onClick = {
                            val bytes = entry.takeIf { it.isNotEmpty() }?.toByteArray(Charsets.UTF_8)
                            authenticate(attempt, bytes)
                            entry = ""
                        },
                    ) { Text(if (s.isEn) "Verify on phone" else "验证手机身份") }
                },
                dismissButton = { TextButton(onClick = { controller.cancel(attempt) }) { Text(s.cancel) } },
                properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn),
            )
        }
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
