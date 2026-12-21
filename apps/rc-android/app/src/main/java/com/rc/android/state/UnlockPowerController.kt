package com.rc.android.state

import android.app.KeyguardManager
import android.content.Context
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricManager.Authenticators.BIOMETRIC_STRONG
import androidx.biometric.BiometricManager.Authenticators.DEVICE_CREDENTIAL
import com.rc.android.nativebridge.RcNative
import java.security.SecureRandom
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow


// 电脑端邀请 5 分钟内有效（rc-unlock 的 OFFER_TTL），手机弹窗窗口与之对齐。
private const val UNLOCK_WINDOW_MS = 300_000L
// 登录组件应答窗口为 10 秒，另留 5 秒给两端调度和网络。
private const val REPLY_MS = 15_000L
internal class UnlockAttempt(
    val token: Long,
    val endpoint: String,
    val nonce: ByteArray,
    val recipient: ByteArray,
    val account: ByteArray,
    val binding: ByteArray,
    val expiresAt: Long = SystemClock.elapsedRealtime() + UNLOCK_WINDOW_MS,
    val accountName: String = "",
    val initial: Boolean = false,
    val denied: Boolean = false,
) {
    val credentialKey = unlockCredentialKey(endpoint, account)
    var secret: ByteArray? = null
    var submitted = false
    var retryHint: String? = null
    var source: String? = null
    var canRemember = false
    var remember = false
    var saveOnAccept = false
    var automatic = false
    val saved: Boolean get() = source != null

    fun selectSaved(records: List<UnlockRecord>, legacy: Boolean): Boolean {
        val bound = records.firstOrNull { it.key == credentialKey }
        source = when {
            denied -> null
            bound != null -> bound.key.takeIf { bound.active || canRemember }
            legacy -> credentialKey
            canRemember && records.any { it.key == UNBOUND } -> UNBOUND
            else -> null
        }
        remember = canRemember && saved && (!legacy || bound != null)
        return canRemember && !denied && bound?.active == true
    }
    // 设置页改密或忘记后，旧回执不能再覆盖同一账号；清旧版只影响未迁移的密码。
    fun affectedByEdit(peer: String, key: String?): Boolean = if (key == null) {
        source == credentialKey && !remember
    } else {
        endpoint == peer && (source == key || credentialKey == key)
    }

    fun matches(token: Long, nonce: ByteArray): Boolean =
        submitted && this.token == token && this.nonce.contentEquals(nonce)

    fun clearSecret() {
        secret?.fill(0)
        secret = null
    }
}

/** 同一条连接上的待处理请求；旧定时器和迟到的回执不能清除新请求。 */
internal class PendingActions {
    var unlock: UnlockAttempt? = null
    private var deferred: UnlockAttempt? = null
    var power: Pair<Long, Int>? = null

    fun defer(next: UnlockAttempt): Boolean {
        // 撤权必须立即处理，否则旧请求的成功回执可能丢掉撤权通知并重新保存密码。
        if (next.denied) return false
        val current = unlock ?: return false
        if (current.nonce.contentEquals(next.nonce)) return true
        if (!current.submitted) return false
        deferred = next
        return true
    }

    fun clearUnlock(): UnlockAttempt? {
        unlock?.clearSecret()
        unlock = null
        return deferred.also { deferred = null }
    }

    fun powerReply(token: Long, requestId: Int, accepted: Boolean): Boolean {
        if (power != (token to requestId)) return false
        // 收到请求后主机还要复核权限，最终拒绝仍使用相同请求号。
        if (!accepted) power = null
        return true
    }
}
internal class PowerConfirmation(val token: Long, val binding: ByteArray, val action: Int)

internal fun canAuthenticateUnlock(context: Context): Boolean = if (Build.VERSION.SDK_INT >= 30) {
    BiometricManager.from(context).canAuthenticate(BIOMETRIC_STRONG or DEVICE_CREDENTIAL) == BiometricManager.BIOMETRIC_SUCCESS
} else {
    BiometricManager.from(context).canAuthenticate(BIOMETRIC_STRONG) == BiometricManager.BIOMETRIC_SUCCESS ||
        context.getSystemService(KeyguardManager::class.java)?.isDeviceSecure == true
}

/** Main-thread owner of one-shot confirmations and secrets; nothing is replayed on a new link. */
internal class UnlockPowerController(
    private val isCurrent: (Long) -> Boolean,
    private val isForeground: () -> Boolean,
    private val remembered: (String) -> Boolean,
    private val isEn: () -> Boolean,
    private val toast: (String) -> Unit,
) {
    private val handler = Handler(Looper.getMainLooper())
    private val random = SecureRandom()
    private var store: UnlockCredentialStore? = null
    private var keyguard: KeyguardManager? = null
    private var intent: UnlockIntent? = null
    private var quiet = false
    val settingsPeer = MutableStateFlow<String?>(null)

    fun arm(token: Long, peer: String) {
        intent = if (remembered(peer)) UnlockIntent(token, peer, SystemClock.elapsedRealtime()) else null
    }

    fun disarm() { intent = null }

    fun storage(context: Context): UnlockCredentialStore? = runCatching {
        store ?: UnlockCredentialStore(context.applicationContext).also { store = it }
    }.getOrElse { storageFailure(); null }

    fun beforeEdit(peer: String, key: String?) {
        if (intent?.endpoint == peer) disarm()
        if (attempt?.affectedByEdit(peer, key) == true) clearUnlock()
    }

    fun forget(context: Context, peer: String): Boolean {
        if (settingsPeer.value == peer) settingsPeer.value = null
        if (intent?.endpoint == peer) disarm()
        val known = attempt?.takeIf { it.endpoint == peer }
        if (known != null) reset()
        return runCatching { checkNotNull(storage(context)).forget(peer, known?.credentialKey) }
            .onFailure { storageFailure() }.isSuccess
    }
    private val pending = PendingActions()
    private val attempt get() = pending.unlock
    private var failure: Pair<String, String>? = null
    private val _canReopen = MutableStateFlow(false)
    val canReopen = _canReopen.asStateFlow()
    private val _waiting = MutableStateFlow<String?>(null)
    val waiting = _waiting.asStateFlow()
    private val _unlockPrompt = MutableStateFlow<UnlockAttempt?>(null)
    val unlockPrompt = _unlockPrompt.asStateFlow()
    private val _powerConfirmation = MutableStateFlow<PowerConfirmation?>(null)
    val powerConfirmation = _powerConfirmation.asStateFlow()

    fun configure(context: Context) {
        keyguard = context.getSystemService(KeyguardManager::class.java)
        storage(context)
        RcNative.nativeSetViewerCaps(store != null && canAuthenticateUnlock(context), true)
    }

    fun reset(connecting: Boolean = false) {
        if (connecting) intent?.onConnecting() else disarm()
        quiet = false
        clearUnlock()
        failure = null
        _powerConfirmation.value = null
        pending.power = null
    }

    private fun clearUnlock(): UnlockAttempt? {
        val next = pending.clearUnlock()
        _canReopen.value = false
        _waiting.value = null
        _unlockPrompt.value = null
        return next
    }

    fun offer(token: Long, nonce: ByteArray, recipient: ByteArray, account: ByteArray, binding: ByteArray, accountName: String, initial: Boolean, denied: Boolean) {
        if (store == null || !isCurrent(token) ||
            nonce.size != 32 || recipient.size != 32 || binding.size != 32 || account.isEmpty()
        ) return
        val endpoint = RcNative.nativeUnlockEndpoint(token, binding).takeIf { it.isNotEmpty() } ?: return
        val next = UnlockAttempt(token, endpoint, nonce, recipient, account, binding,
            accountName = accountName, initial = initial, denied = denied)
        if (!pending.defer(next)) showOffer(next)
    }

    private fun showOffer(next: UnlockAttempt) {
        clearUnlock()
        val remaining = next.expiresAt - SystemClock.elapsedRealtime()
        if (remaining <= 0 || !isCurrent(next.token) ||
            RcNative.nativeUnlockEndpoint(next.token, next.binding) != next.endpoint
        ) return
        val automatic = intent?.take(next, SystemClock.elapsedRealtime(), isForeground()) == true
        disarm()
        val eligible = runCatching {
            val vault = checkNotNull(store)
            if (next.denied) {
                if (settingsPeer.value == next.endpoint) settingsPeer.value = null
                vault.forget(next.endpoint, next.credentialKey)
                toast(if (isEn()) "This PC does not grant unattended access. Saved unlocks cleared." else "电脑未授权免确认连接，已清除本机对应解锁记录")
            }
            next.canRemember = remembered(next.endpoint) && !next.denied && next.accountName.isNotBlank()
            next.selectSaved(vault.records(next.endpoint), vault.hasLegacy(next.endpoint, next.credentialKey))
        }.getOrElse {
            storageFailure()
            return
        }
        next.retryHint = failure?.takeIf { it.first == next.credentialKey }?.second
        failure = null
        pending.unlock = next
        when {
            !isForeground() || quiet -> _canReopen.value = true
            automatic && eligible && deviceUnlocked() -> {
                next.automatic = true
                authenticated(next)
            }
            else -> _unlockPrompt.value = next
        }
        handler.postDelayed({
            if (attempt === next && !next.submitted) {
                val visible = !_canReopen.value
                clearUnlock()
                if (visible) expired()
            }
        }, remaining)
    }

    fun forgetPassword(challenge: UnlockAttempt) {
        if (attempt !== challenge || challenge.submitted) return
        val source = challenge.source ?: return
        runCatching { checkNotNull(store).delete(challenge.endpoint, source) }.onFailure { storageFailure(); return }
        challenge.source = null
        challenge.remember = false
        cancel(challenge)
    }
    fun reopen() {
        val current = attempt ?: return
        if (!_canReopen.value || !isCurrent(current.token) || !isForeground()) return
        if (SystemClock.elapsedRealtime() >= current.expiresAt ||
            RcNative.nativeUnlockEndpoint(current.token, current.binding) != current.endpoint
        ) {
            clearUnlock()
            expired()
            return
        }
        _canReopen.value = false
        _unlockPrompt.value = current
    }

    private fun expired() {
        toast(if (isEn()) "Unlock invitation expired. Reconnect to request another." else "解锁邀请已过期，重新连接可获取新邀请")
    }

    fun beginAuthentication(challenge: UnlockAttempt, secret: ByteArray?): Boolean {
        if (_unlockPrompt.value !== challenge || !isCurrent(challenge.token) || !isForeground()) {
            secret?.fill(0)
            return false
        }
        if (secret == null && !challenge.saved) return false
        if (secret != null && (secret.isEmpty() || secret.size > 1024 || secret.contains(0.toByte()))) {
            secret.fill(0)
            toast(if (isEn()) "Enter a valid Windows account password" else "请输入有效的 Windows 账号密码")
            return false
        }
        challenge.automatic = false
        if (secret != null) challenge.source = null
        challenge.secret = secret
        _unlockPrompt.value = null
        return true
    }

    fun cancel(challenge: UnlockAttempt) {
        challenge.clearSecret()
        if (attempt === challenge && !challenge.submitted) {
            _unlockPrompt.value = null
            _canReopen.value = true
        }
    }

    private fun deviceUnlocked(): Boolean = keyguard?.let { it.isDeviceSecure && !it.isDeviceLocked && !it.isKeyguardLocked } == true
    fun authenticated(challenge: UnlockAttempt) {
        if (attempt !== challenge || challenge.submitted || _canReopen.value || _unlockPrompt.value != null) return
        if (SystemClock.elapsedRealtime() >= challenge.expiresAt) {
            clearUnlock()
            expired()
            return
        }
        if (!isCurrent(challenge.token) || !isForeground() ||
            RcNative.nativeUnlockEndpoint(challenge.token, challenge.binding) != challenge.endpoint
        ) {
            clearUnlock()
            toast(if (isEn()) "Unlock not sent. Reconnect and try again." else "连接状态已变化，未发送解锁请求，请重新连接")
            return
        }
        if (challenge.saved) {
            if ((challenge.canRemember && !remembered(challenge.endpoint)) || (challenge.automatic && !deviceUnlocked())) {
                cancel(challenge)
                return
            }
            challenge.secret = runCatching { store?.read(challenge.endpoint, checkNotNull(challenge.source)) }.getOrElse {
                storageFailure()
                cancel(challenge)
                return
            }
        }
        val secret = challenge.secret ?: run {
            storageFailure()
            challenge.source = null
            cancel(challenge)
            return
        }
        challenge.submitted = RcNative.nativeSubmitUnlock(
            challenge.token, challenge.nonce, challenge.recipient, challenge.account, challenge.binding, secret,
        )
        // 只有首次绑定需要将密码保留到回执；已授权的连接发出后立即清空。
        if (!challenge.saveOnAccept || challenge.automatic) challenge.clearSecret()
        if (!challenge.submitted) {
            clearUnlock()
            toast(if (isEn()) "Unlock request was not sent; the connection or capability changed" else "解锁请求未发送：连接或能力已变化")
            return
        }
        _waiting.value = if (isEn()) "Waiting for Windows to unlock…" else "正在等待 Windows 解锁…"
        handler.postDelayed({
            if (attempt === challenge && challenge.submitted) {
                finish(challenge, false, if (isEn()) "No reply. Check the remote screen before reconnecting."
                    else "未收到解锁结果，请先查看远程画面，仍锁屏可重新连接", timedOut = true)
            }
        }, REPLY_MS)
    }

    fun result(token: Long, nonce: ByteArray, status: Int) {
        val current = attempt?.takeIf { isCurrent(token) && it.matches(token, nonce) } ?: return
        val storageUpdated = runCatching {
            if (status == 0) {
                if (current.saveOnAccept && current.canRemember && remembered(current.endpoint)) {
                    current.secret?.let { store?.save(current.endpoint, current.credentialKey, current.accountName, it,
                        active = true, bindPending = current.source == UNBOUND) }
                }
            } else if (status == 1) {
                // 本次临时输入被拒不应删除另一个已保存的密码。
                current.source?.let { store?.delete(current.endpoint, it) }
            }
        }.isSuccess
        val result = if (isEn()) when (status) {
            0 -> "Windows accepted the unlock"
            1 -> "Windows refused sign-in. Check the account password."
            2 -> "The unlock invitation expired."
            4 -> "Windows did not confirm unlock. Check the remote screen."
            5 -> "Open the Windows sign-in screen, then retry."
            else -> "Invalid unlock request. Check the connection."
        } else when (status) {
            0 -> "Windows 已接受解锁"
            1 -> "Windows 拒绝了登录，请核对账号密码"
            2 -> "上次解锁邀请已过期"
            4 -> "Windows 未确认解锁，请先查看远程画面"
            5 -> "Windows 登录组件未就绪，请先显示远程登录界面"
            else -> "解锁请求无效，请检查连接"
        }
        finish(current, status == 0, if (storageUpdated) result else {
            if (isEn()) "$result Secure storage could not be updated." else "$result。无法更新安全密码存储。"
        })
    }

    private fun finish(current: UnlockAttempt, accepted: Boolean, message: String, timedOut: Boolean = false) {
        val next = clearUnlock()
        failure = if (accepted) null else current.credentialKey to message
        quiet = !accepted && (current.automatic || timedOut)
        toast(message)
        if (!accepted && next != null) showOffer(next)
    }

    fun askPower(token: Long, action: Int) {
        if (action !in 0..1 || !isCurrent(token) || !isForeground()) return
        if (pending.power != null) {
            toast(if (isEn()) "Waiting for the previous power request" else "正在等待上一次电源操作结果")
            return
        }
        val binding = RcNative.nativePowerBinding(token) ?: return
        _powerConfirmation.value = PowerConfirmation(token, binding, action)
    }

    fun dismissPower() { _powerConfirmation.value = null }

    fun confirmPower(confirmation: PowerConfirmation) {
        if (_powerConfirmation.value !== confirmation) return
        dismissPower()
        if (!isCurrent(confirmation.token) || !isForeground()) return
        if (pending.power != null) return
        val id = random.nextInt()
        val request = confirmation.token to id
        pending.power = request
        if (!RcNative.nativeRequestPower(confirmation.token, confirmation.binding, confirmation.action, id)) {
            pending.power = null
            toast(if (isEn()) "Power request was not sent; the connection or capability changed" else "电源请求未发送：连接或能力已变化")
            return
        }
        handler.postDelayed({
            if (pending.power === request) {
                pending.power = null
                if (isCurrent(confirmation.token)) toast(if (isEn()) "Power state unknown. Check the PC before retrying."
                    else "未确认电源状态，请先检查电脑再决定是否重试")
            }
        }, REPLY_MS)
    }

    fun powerReply(token: Long, requestId: Int, accepted: Boolean, reason: String) {
        if (!isCurrent(token) || !pending.powerReply(token, requestId, accepted)) return
        toast(if (accepted) {
            if (isEn()) "PC received the power request" else "电脑已收到电源请求，正在处理"
        } else reason.ifEmpty { if (isEn()) "Power request refused" else "电源请求被拒绝" })
    }

    private fun storageFailure() {
        toast(if (isEn()) "Secure password storage is unavailable" else "安全密码存储不可用")
    }
}
