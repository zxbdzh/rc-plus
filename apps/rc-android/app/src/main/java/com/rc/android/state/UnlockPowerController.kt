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
    var saved = false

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
    private val isEn: () -> Boolean,
    private val toast: (String) -> Unit,
) {
    private val handler = Handler(Looper.getMainLooper())
    private val random = SecureRandom()
    private var store: UnlockCredentialStore? = null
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
        store = runCatching { store ?: UnlockCredentialStore(context.applicationContext) }.getOrNull()
        RcNative.nativeSetViewerCaps(store != null && canAuthenticateUnlock(context), true)
    }

    fun reset() {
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
        next.saved = runCatching { store?.contains(next.credentialKey) == true }.getOrElse {
            storageFailure()
            return
        }
        next.retryHint = failure?.takeIf { it.first == next.credentialKey }?.second
        failure = null
        pending.unlock = next
        if (isForeground()) _unlockPrompt.value = next else _canReopen.value = true
        handler.postDelayed({
            if (attempt === next && !next.submitted) {
                val visible = !_canReopen.value
                clearUnlock()
                if (visible) expired()
            }
        }, remaining)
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
        if (secret != null) challenge.saved = false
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
            challenge.secret = runCatching { store?.read(challenge.credentialKey) }.getOrElse {
                storageFailure()
                cancel(challenge)
                return
            }
        }
        val secret = challenge.secret ?: run {
            storageFailure()
            challenge.saved = false
            cancel(challenge)
            return
        }
        challenge.submitted = RcNative.nativeSubmitUnlock(
            challenge.token, challenge.nonce, challenge.recipient, challenge.account, challenge.binding, secret,
        )
        if (challenge.saved) challenge.clearSecret()
        if (!challenge.submitted) {
            clearUnlock()
            toast(if (isEn()) "Unlock request was not sent; the connection or capability changed" else "解锁请求未发送：连接或能力已变化")
            return
        }
        _waiting.value = if (isEn()) "Waiting for Windows to unlock…" else "正在等待 Windows 解锁…"
        handler.postDelayed({
            if (attempt === challenge && challenge.submitted) {
                finish(challenge, false, if (isEn()) "No reply. Check the remote screen before reconnecting."
                    else "未收到解锁结果，请先查看远程画面，仍锁屏可重新连接")
            }
        }, REPLY_MS)
    }

    fun result(token: Long, nonce: ByteArray, status: Int) {
        val current = attempt?.takeIf { isCurrent(token) && it.matches(token, nonce) } ?: return
        val storageUpdated = runCatching {
            if (status == 0) {
                if (!current.saved) current.secret?.let { store?.save(current.credentialKey, it) }
            } else if (status == 1) {
                store?.delete(current.credentialKey)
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

    private fun finish(current: UnlockAttempt, accepted: Boolean, message: String) {
        val next = clearUnlock()
        failure = if (accepted) null else current.credentialKey to message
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
