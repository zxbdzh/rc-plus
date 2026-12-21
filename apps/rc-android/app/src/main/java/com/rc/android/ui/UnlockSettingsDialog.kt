package com.rc.android.ui

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import com.rc.android.state.RcViewModel
import com.rc.android.state.UNBOUND
import com.rc.android.state.UnlockRecord
import com.rc.android.state.canAuthenticateUnlock

@Composable
internal fun RememberWindows(checked: Boolean, change: (Boolean) -> Unit) {
    val en = RcL10n.current.isEn
    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).toggleable(checked, role = Role.Checkbox, onValueChange = change),
        verticalAlignment = Alignment.CenterVertically) {
        Checkbox(checked, onCheckedChange = null)
        Spacer(Modifier.width(10.dp))
        Text(if (en) "Remember password and unlock automatically on connect" else "记住密码并在连接时自动解锁")
    }
    if (checked) Text(if (en) "Anyone using this unlocked phone could open the remote desktop."
        else "能使用这台已解锁手机的人也可能进入远程桌面。", style = MaterialTheme.typography.bodySmall)
}

@Composable
internal fun WindowsPassword(value: String, change: (String) -> Unit) {
    val en = RcL10n.current.isEn
    OutlinedTextField(value, { if (it.length <= 1024) change(it) }, Modifier.fillMaxWidth(),
        label = { Text(if (en) "Windows password (not PIN)" else "Windows 账号密码（非 PIN）") },
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
        visualTransformation = PasswordVisualTransformation(), singleLine = true)
}

@Composable
internal fun UnlockSettingsDialog(vm: RcViewModel, verify: ((Boolean) -> Unit) -> Unit) {
    val controller = vm.unlockPower
    val peer by controller.settingsPeer.collectAsState()
    val id = peer ?: return
    val devices by vm.devices.collectAsState()
    val device = devices.firstOrNull { it.id == id && it.remembered }
    val context = LocalContext.current
    val vault = remember(id) { controller.storage(context) }
    val en = RcL10n.current.isEn
    fun close() { controller.settingsPeer.value = null }
    if (vault == null || device == null) {
        LaunchedEffect(id) { close() }
        return
    }
    val records = remember(id) { runCatching { vault.records(id) }.getOrNull() }
    if (records == null) {
        LaunchedEffect(id) { vm.showToast(if (en) "Cannot read secure storage" else "无法读取安全存储"); close() }
        return
    }
    val form = remember(id) { UnlockSettingsForm(records) }
    val record = form.record
    fun applyChange(block: () -> Unit) {
        controller.beforeEdit(id, record?.key)
        if (runCatching(block).isSuccess) close() else form.error = true
    }
    form.Dialog(device.name, ::close) {
        when {
            form.clearOld -> applyChange { vault.clearLegacy() }
            record == null -> close()
            form.forgetting -> applyChange { vault.delete(id, record.key) }
            !form.checked || form.entry.isEmpty() -> return@Dialog
            !canAuthenticateUnlock(context) -> form.error = true
            else -> {
                form.busy = true
                val bytes = form.entry.toByteArray()
                form.entry = ""
                verify { ok ->
                    try {
                        if (ok && controller.settingsPeer.value == id && vm.devices.value.any { it.id == id && it.remembered }) {
                            applyChange { vault.save(id, record.key, record.name, bytes, active = false) }
                        }
                    } finally { bytes.fill(0); form.busy = false }
                }
            }
        }
    }
}

// 每台设备只保留当前编辑状态，切换账号时不沿用输入，也不将密码存入可恢复的界面状态。
internal class UnlockSettingsForm(val records: List<UnlockRecord>) {
    var record by mutableStateOf<UnlockRecord?>(null)
        private set
    var checked by mutableStateOf(false)
    var clearOld by mutableStateOf(false)
    var entry by mutableStateOf("")
    var busy by mutableStateOf(false)
    var error by mutableStateOf(false)
    val exists: Boolean get() = record?.let { it in records } == true
    val forgetting: Boolean get() = exists && !checked
    val canConfirm: Boolean get() = !busy && (record == null || forgetting || (checked && entry.isNotEmpty()))

    fun select(next: UnlockRecord?) {
        record = next
        checked = next != null && next in records
        entry = ""
        clearOld = false
        error = false
    }
}

@Composable
internal fun UnlockSettingsForm.Dialog(deviceName: String, close: () -> Unit, confirm: () -> Unit) {
    val en = RcL10n.current.isEn
    val record = this.record
    fun label(r: UnlockRecord) = r.name.ifEmpty { if (en) "Preset password" else "预存密码" }
    fun back() {
        if (busy) return
        if (record == null && !clearOld) close() else select(null)
    }
    AlertDialog(
        onDismissRequest = ::back,
        title = { Text((if (en) "Windows unlock · " else "Windows 解锁 · ") + deviceName,
            maxLines = 2, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                when {
                    clearOld -> Text(if (en) "Remove all unmigrated saved entries on this phone, including other PCs? Bound accounts will not change."
                        else "清除本机所有未迁移的旧密码？会影响其他电脑，不影响新绑定的账号。")
                    record == null -> {
                        Text(if (en) "Confirm the account at the first unlock. Older saved entries can be enabled there without retyping."
                            else "首次解锁时核对账号。旧密码可在那时勾选启用，无需重输。")
                        for (r in records) {
                            TextButton(onClick = { select(r) }) {
                                Text(label(r) + " · " + if (r.active) (if (en) "Enabled" else "已开启") else (if (en) "Needs confirmation" else "待核对账号"))
                            }
                        }
                        if (records.none { it.key == UNBOUND }) {
                            TextButton(onClick = { select(UnlockRecord(UNBOUND, "", false)) }) {
                                Text(if (en) "Preset a password" else "预存密码")
                            }
                        }
                        TextButton(onClick = { clearOld = true }) {
                            Text(if (en) "Clear all legacy saved entries…" else "清除本机全部旧版密码…")
                        }
                    }
                    else -> {
                        Text(label(record))
                        RememberWindows(checked) { checked = it; if (!it) entry = "" }
                        if (checked) {
                            WindowsPassword(entry) { entry = it }
                            if (exists) Text(if (en) "Replacing this password pauses auto-unlock until the next verified unlock."
                                else "覆盖后暂停自动解锁，下次核对账号并解锁成功后恢复。")
                        } else if (exists) Text(if (en) "Forget this password on this phone and turn off auto-unlock?"
                            else "确认关闭自动解锁并忘记本机这条密码？")
                    }
                }
                if (error) Text(if (en) "Check your screen lock and password. No change confirmed." else "未能确认更改，请检查手机锁屏设置和密码。", color = MaterialTheme.colorScheme.error)
            }
        },
        confirmButton = {
            TextButton(enabled = canConfirm, onClick = confirm) { Text(when {
                clearOld -> if (en) "Clear all legacy" else "确认清除旧密码"
                record == null -> if (en) "Done" else "完成"
                forgetting -> if (en) "Forget" else "确认忘记"
                exists -> if (en) "Verify and replace" else "验证并覆盖"
                else -> if (en) "Verify and save" else "验证并保存"
            }) }
        },
        dismissButton = { if (record != null || clearOld) TextButton(onClick = ::back) { Text(RcL10n.current.cancel) } },
        properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn),
    )
}
