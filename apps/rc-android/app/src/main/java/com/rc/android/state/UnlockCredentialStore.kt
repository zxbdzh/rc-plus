package com.rc.android.state

import android.content.Context
import androidx.security.crypto.EncryptedSharedPreferences
import androidx.security.crypto.MasterKey
import java.security.MessageDigest

internal fun unlockCredentialKey(endpoint: String, account: ByteArray): String =
    MessageDigest.getInstance("SHA-256").run {
        update(endpoint.toByteArray(Charsets.UTF_8))
        update(0.toByte())
        digest(account).joinToString("") { "%02x".format(it.toInt() and 0xff) }
    }

@Suppress("DEPRECATION")
internal class UnlockCredentialStore(context: Context) {
    private val prefs = EncryptedSharedPreferences.create(
        context,
        "remote_unlock_credentials",
        MasterKey.Builder(context).setKeyScheme(MasterKey.KeyScheme.AES256_GCM).build(),
        EncryptedSharedPreferences.PrefKeyEncryptionScheme.AES256_SIV,
        EncryptedSharedPreferences.PrefValueEncryptionScheme.AES256_GCM,
    )

    fun contains(key: String): Boolean = prefs.contains(key)
    fun read(key: String): ByteArray? = prefs.getString(key, null)?.toByteArray(Charsets.UTF_8)
    fun save(key: String, secret: ByteArray) {
        check(prefs.edit().putString(key, secret.toString(Charsets.UTF_8)).commit())
    }
    fun delete(key: String) {
        check(prefs.edit().remove(key).commit())
    }
}
