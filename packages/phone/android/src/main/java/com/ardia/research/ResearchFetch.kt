package com.ardia.research

import java.io.InterruptedIOException
import java.net.InetAddress
import java.net.ProtocolException
import java.net.Proxy
import java.net.UnknownHostException
import java.util.concurrent.TimeUnit
import javax.net.SocketFactory
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import okhttp3.Call
import okhttp3.CookieJar
import okhttp3.Dns
import okhttp3.HttpUrl
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response

class ResearchAddressRefused : UnknownHostException("refused: not a public address")

class ResearchDns(private val resolver: Dns = Dns.SYSTEM) : Dns {
    override fun lookup(hostname: String): List<InetAddress> {
        if (!ResearchAddressPolicy.allowsHost(hostname)) throw ResearchAddressRefused()
        val addresses = resolver.lookup(hostname)
        if (addresses.isEmpty() || addresses.any { !ResearchAddressPolicy.isPublic(it) }) throw ResearchAddressRefused()
        return addresses
    }
}

class ResearchFetch(private val dns: Dns = ResearchDns(), socketFactory: SocketFactory? = null) {
    private val client: OkHttpClient = OkHttpClient.Builder()
        .cookieJar(CookieJar.NO_COOKIES)
        .cache(null)
        .proxy(Proxy.NO_PROXY)
        .followRedirects(false)
        .followSslRedirects(false)
        .dns(dns)
        .apply { if (socketFactory != null) socketFactory(socketFactory) }
        .build()

    suspend fun <T> exchange(request: Request, timeoutMillis: Long, allowsHop: (HttpUrl) -> Boolean = ResearchAddressPolicy::allowsUrl, read: (Response) -> T): T = coroutineScope {
        val calls = Calls()
        val guard = launch(Dispatchers.Unconfined, start = CoroutineStart.UNDISPATCHED) {
            try {
                awaitCancellation()
            } finally {
                calls.cancel()
            }
        }
        try {
            withContext(Dispatchers.IO) { open(request, timeoutMillis, allowsHop, calls).use { read(it) } }
        } finally {
            guard.cancel()
        }
    }

    private fun open(request: Request, timeoutMillis: Long, allowsHop: (HttpUrl) -> Boolean, calls: Calls): Response {
        val deadline = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(timeoutMillis)
        if (request.method != "GET" || request.body != null) throw ProtocolException("only GET")
        var current = request
        var hops = 0
        while (true) {
            if (!allowsHop(current.url)) throw ResearchAddressRefused()
            val remaining = TimeUnit.NANOSECONDS.toMillis(deadline - System.nanoTime())
            if (remaining <= 0) throw InterruptedIOException("timeout")
            val call = calls.start(client.newBuilder().callTimeout(remaining, TimeUnit.MILLISECONDS).build().newCall(current))
            val response = call.execute()
            if (!response.isRedirect) return response
            val next = response.header("Location")?.let { location -> runCatching { current.url.resolve(location) }.getOrNull() } ?: return response
            response.close()
            if (++hops > MAXIMUM_REDIRECTS) throw ProtocolException("too many redirects")
            val sameOrigin = next.scheme == current.url.scheme && next.host == current.url.host && next.port == current.url.port
            current = current.newBuilder().url(next).apply { if (!sameOrigin) CROSS_ORIGIN_DROPPED.forEach(::removeHeader) }.build()
        }
    }

    private class Calls {
        private var current: Call? = null
        private var cancelled = false

        @Synchronized
        fun start(call: Call): Call {
            if (cancelled) call.cancel()
            current = call
            return call
        }

        @Synchronized
        fun cancel() {
            cancelled = true
            current?.cancel()
        }
    }

    companion object {
        const val MAXIMUM_REDIRECTS = 10
        private val CROSS_ORIGIN_DROPPED = listOf("Authorization", "Cookie", "Proxy-Authorization")
    }
}
