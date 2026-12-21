package com.rc.android.state

import android.content.Context
import android.content.SharedPreferences
import androidx.security.crypto.EncryptedSharedPreferences
import androidx.security.crypto.MasterKey
import java.security.MessageDigest

internal fun unlockCredentialKey(endpoint: String, account: ByteArray): String =
    MessageDigest.getInstance("SHA-256").run {
        update(endpoint.toByteArray(Charsets.UTF_8))
        update(0.toByte())
        digest(account).joinToString("") { "%02x".format(it.toInt() and 0xff) }
    }

internal const val UNBOUND = "pending"
internal data class UnlockRecord(val key: String, val name: String, val active: Boolean)

/** 只允许从主动连接领取一次授权；补发、自动重连和后台恢复不产生新的授权。 */
internal class UnlockIntent(private val token: Long, val endpoint: String, private val start: Long) {
    private var spent = false
    private var connectingSeen = false

    // 首次拨号和断线重拨共用会话编号，也都会上报 connecting；第二次起不再沿用点击授权。
    fun onConnecting() {
        if (connectingSeen) spent = true
        connectingSeen = true
    }
    fun take(offer: UnlockAttempt, now: Long, foreground: Boolean): Boolean {
        if (spent || token != offer.token || endpoint != offer.endpoint) return false
        spent = true
        return foreground && offer.initial && !offer.denied && offer.accountName.isNotBlank() && now - start in 0L..15_000L
    }
}

@Suppress("DEPRECATION")
internal class UnlockCredentialStore(private val context: Context) {
    private val master = MasterKey.Builder(context).setKeyScheme(MasterKey.KeyScheme.AES256_GCM).build()
    private fun encrypted(file: String) = EncryptedSharedPreferences.create(
        context, file, master,
        EncryptedSharedPreferences.PrefKeyEncryptionScheme.AES256_SIV,
        EncryptedSharedPreferences.PrefValueEncryptionScheme.AES256_GCM,
    )
    private val legacy = encrypted("remote_unlock_credentials")
    private val prefs = encrypted("remote_unlock_accounts")

    // 新旧分库存放，清理所有旧版条目时不需要读取任何密码，也不会清掉新授权。
    private fun keys(peer: String) = prefs.getStringSet(peer, emptySet()).orEmpty()
    fun records(peer: String) = keys(peer).map { key ->
        UnlockRecord(key, prefs.getString("$peer:$key:name", "").orEmpty(), prefs.getBoolean("$peer:$key:active", false))
    }.sortedBy { it.name }

    fun hasLegacy(peer: String, key: String) = !prefs.getBoolean("$peer:blocked", false) && legacy.contains(key)
    fun read(peer: String, key: String): ByteArray? = when {
        key in keys(peer) -> prefs.getString("$peer:$key", null)
        hasLegacy(peer, key) -> legacy.getString(key, null)
        else -> null
    }?.toByteArray(Charsets.UTF_8)

    private fun SharedPreferences.Editor.erase(peer: String, key: String) =
        remove("$peer:$key").remove("$peer:$key:name").remove("$peer:$key:active")

    fun save(peer: String, key: String, name: String, secret: ByteArray, active: Boolean, bindPending: Boolean = false) {
        require(secret.isNotEmpty() && secret.size <= 1024 && !secret.contains(0.toByte()))
        require(!active || (key != UNBOUND && name.isNotBlank()))
        val editor = prefs.edit()
        val index = keys(peer).toMutableSet()
        if (bindPending) {
            editor.erase(peer, UNBOUND)
            index.remove(UNBOUND)
        }
        index.add(key)
        // 删除旧副本失败时不能允许后续错误回退到旧密码。
        if (key != UNBOUND) check(legacy.edit().remove(key).commit())
        check(editor.putStringSet(peer, index).putString("$peer:$key", secret.toString(Charsets.UTF_8))
            .putString("$peer:$key:name", name).putBoolean("$peer:$key:active", active).commit())
    }

    fun delete(peer: String, key: String) {
        if (key != UNBOUND) check(legacy.edit().remove(key).commit())
        val remaining = keys(peer) - key
        val editor = prefs.edit().erase(peer, key)
        if (remaining.isEmpty()) editor.remove(peer) else editor.putStringSet(peer, remaining)
        check(editor.commit())
    }

    fun forget(peer: String, knownKey: String? = null) {
        val editor = prefs.edit().putBoolean("$peer:blocked", true).remove(peer)
        keys(peer).forEach { editor.erase(peer, it) }
        check(editor.commit())
        if (knownKey != null) check(legacy.edit().remove(knownKey).commit())
    }

    fun clearLegacy() = check(legacy.edit().clear().commit())
}
