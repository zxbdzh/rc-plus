package com.rc.android.state

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Test

class UnlockCredentialStoreTest {
    @Test
    fun keyUsesTheHostEndpointAndRawAccountSid() {
        val sid = byteArrayOf(1, 0, -1, -128)
        val key = unlockCredentialKey("host-endpoint", sid)
        assertEquals("ce59df4f0fed60f165c5d0eaff6b3a49629ef5ff95fc4c9f34404a4616a27137", key)
        assertNotEquals(key, unlockCredentialKey("other-host", sid))
        assertNotEquals(key, unlockCredentialKey("host-endpoint", byteArrayOf(1, 0, -128, -1)))
    }
}
