package com.ardia.sync

import java.security.PublicKey
import java.util.concurrent.atomic.AtomicLong

data class LoginConnection(val id: String, val transition: Long)

fun interface PasswordKeyWrapper {
    fun wrap(public: PublicKey, binding: ByteArray): ByteArray?
}

interface LoginSink {
    fun transition(): Long

    fun endConnection(after: Long? = null): Long?

    fun session(connection: LoginConnection): Boolean

    fun mirror(connection: LoginConnection, owners: List<SyncedLoginOwner>?, truncated: Boolean, profiles: List<SyncedProfile>, current: Boolean, wrapper: PasswordKeyWrapper, countEvents: Boolean = true)

    fun revoke(): Boolean

    companion object {
        val none: LoginSink get() = NoLogins()
    }
}

private class NoLogins : LoginSink {
    private val transitions = AtomicLong()

    override fun transition(): Long = transitions.get()

    override fun endConnection(after: Long?): Long? = synchronized(this) {
        if (after != null && after != transitions.get()) null else transitions.incrementAndGet()
    }

    override fun session(connection: LoginConnection): Boolean = connection.transition == transitions.get()

    override fun mirror(connection: LoginConnection, owners: List<SyncedLoginOwner>?, truncated: Boolean, profiles: List<SyncedProfile>, current: Boolean, wrapper: PasswordKeyWrapper, countEvents: Boolean) = Unit

    override fun revoke() = true
}
