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
internal class UnlockAttempt(
    val token: Long,
    val endpoint: String,
    val nonce: ByteArray,
    val recipient: ByteArray,
    val account: ByteArray,
    val binding: ByteArray,
    val saved: Boolean,
) {
    val credentialKey = unlockCredentialKey(endpoint, account)
    var secret: ByteArray? = null
    var submitted = false
    val expiresAt = SystemClock.elapsedRealtime() + UNLOCK_WINDOW_MS

    fun matches(token: Long, nonce: ByteArray): Boolean =
        submitted && this.token == token && this.nonce.contentEquals(nonce)

    fun clearSecret() {
        secret?.fill(0)
        secret = null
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
    private var attempt: UnlockAttempt? = null
    private val _unlockPrompt = MutableStateFlow<UnlockAttempt?>(null)
    val unlockPrompt = _unlockPrompt.asStateFlow()
    private val _powerConfirmation = MutableStateFlow<PowerConfirmation?>(null)
    val powerConfirmation = _powerConfirmation.asStateFlow()
    private var powerRequest: Pair<Long, Int>? = null

    fun configure(context: Context) {
        store = runCatching { store ?: UnlockCredentialStore(context.applicationContext) }.getOrNull()
        RcNative.nativeSetViewerCaps(store != null && canAuthenticateUnlock(context), true)
    }

    fun reset() {
        clearUnlock()
        _powerConfirmation.value = null
        powerRequest = null
    }

    private fun clearUnlock() {
        attempt?.clearSecret()
        attempt = null
        _unlockPrompt.value = null
    }

    fun offer(token: Long, nonce: ByteArray, recipient: ByteArray, account: ByteArray, binding: ByteArray) {
        val credentials = store ?: return
        if (!isCurrent(token) || !isForeground() ||
            nonce.size != 32 || recipient.size != 32 || binding.size != 32 || account.isEmpty()
        ) return
        val endpoint = RcNative.nativeUnlockEndpoint(token, binding).takeIf { it.isNotEmpty() } ?: return
        if (attempt?.let { it.token == token && (it.submitted || it.nonce.contentEquals(nonce)) } == true) return
        clearUnlock()
        val saved = runCatching { credentials.contains(unlockCredentialKey(endpoint, account)) }.getOrElse {
            storageFailure()
            return
        }
        val next = UnlockAttempt(token, endpoint, nonce, recipient, account, binding, saved)
        attempt = next
        _unlockPrompt.value = next
        handler.postDelayed({
            if (attempt === next && !next.submitted) cancel(next)
        }, 30_000L)
        }, UNLOCK_WINDOW_MS)

    fun beginAuthentication(challenge: UnlockAttempt, secret: ByteArray?): Boolean {
        if (_unlockPrompt.value !== challenge || !isCurrent(challenge.token) || !isForeground()) {
            secret?.fill(0)
            return false
        }
        if (secret != null && (secret.size > 1024 || secret.contains(0.toByte()))) {
            secret.fill(0)
            toast(if (isEn()) "Windows password is too long or contains a NUL character" else "Windows 密码过长或含空字符")
            return false
        }
        challenge.secret = secret
        _unlockPrompt.value = null
        return true
    }

    fun cancel(challenge: UnlockAttempt) {
        challenge.clearSecret()
        if (attempt === challenge) {
            attempt = null
            _unlockPrompt.value = null
        }
    }

    fun authenticated(challenge: UnlockAttempt) {
        if (attempt !== challenge || challenge.submitted || SystemClock.elapsedRealtime() >= challenge.expiresAt ||
            !isCurrent(challenge.token) || !isForeground() ||
            RcNative.nativeUnlockEndpoint(challenge.token, challenge.binding) != challenge.endpoint
        ) {
            cancel(challenge)
            return
        }
        if (challenge.saved) {
            challenge.secret = runCatching { store?.read(challenge.credentialKey) }.getOrElse {
                storageFailure()
                cancel(challenge)
                return
            }
        }
        val secret = challenge.secret ?: run { cancel(challenge); return }
        challenge.submitted = RcNative.nativeSubmitUnlock(
            challenge.token, challenge.nonce, challenge.recipient, challenge.account, challenge.binding, secret,
        )
        if (challenge.saved) challenge.clearSecret()
        if (!challenge.submitted) {
            cancel(challenge)
            toast(if (isEn()) "Unlock request was not sent; the connection or capability changed" else "解锁请求未发送：连接或能力已变化")
        }
    }

    fun result(token: Long, nonce: ByteArray, status: Int) {
        val current = attempt?.takeIf { isCurrent(token) && it.matches(token, nonce) } ?: return
        val storageUpdated = runCatching {
            if (status == 0) {
                if (!current.saved) current.secret?.let { store?.save(current.credentialKey, it) }
            } else {
                store?.delete(current.credentialKey)
            }
        }.isSuccess
        cancel(current)
        val result = if (isEn()) when (status) {
            0 -> "Unlock accepted"
            1 -> "Unlock rejected. You can still unlock manually."
            2 -> "Unlock expired. You can still unlock manually."
            else -> "Invalid unlock request. You can still unlock manually."
        } else when (status) {
            0 -> "解锁已接受"
            1 -> "解锁被拒绝；仍可手动解锁"
            2 -> "解锁已过期；仍可手动解锁"
            else -> "解锁请求无效；仍可手动解锁"
        }
        toast(if (storageUpdated) result else {
            if (isEn()) "$result Secure storage could not be updated." else "$result。无法更新安全密码存储。"
        })
    }

    fun askPower(token: Long, action: Int) {
        if (action !in 0..1 || powerRequest != null || !isCurrent(token) || !isForeground()) return
        val binding = RcNative.nativePowerBinding(token) ?: return
        _powerConfirmation.value = PowerConfirmation(token, binding, action)
    }

    fun dismissPower() { _powerConfirmation.value = null }

    fun confirmPower(confirmation: PowerConfirmation) {
        if (_powerConfirmation.value !== confirmation) return
        dismissPower()
        if (!isCurrent(confirmation.token) || !isForeground()) return
        var id = random.nextInt()
        while (id == powerRequest?.second) id = random.nextInt()
        powerRequest = confirmation.token to id
        if (!RcNative.nativeRequestPower(confirmation.token, confirmation.binding, confirmation.action, id)) {
            powerRequest = null
            toast(if (isEn()) "Power request was not sent; the connection or capability changed" else "电源请求未发送：连接或能力已变化")
        }
    }

    fun powerReply(token: Long, requestId: Int, accepted: Boolean, reason: String) {
        if (powerRequest != (token to requestId) || !isCurrent(token)) return
        powerRequest = null
        toast(if (accepted) {
            if (isEn()) "Power request accepted" else "电源请求已接受"
        } else reason.ifEmpty { if (isEn()) "Power request refused" else "电源请求被拒绝" })
    }

    private fun storageFailure() {
        toast(if (isEn()) "Secure password storage is unavailable" else "安全密码存储不可用")
    }
}
