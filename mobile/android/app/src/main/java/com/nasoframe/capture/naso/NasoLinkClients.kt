package com.nasoframe.capture.naso

import java.net.Proxy
import java.security.cert.X509Certificate
import java.util.concurrent.TimeUnit
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLPeerUnverifiedException
import okhttp3.ConnectionSpec
import okhttp3.Dispatcher
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.TlsVersion

internal class NasoLinkClients {
  private val clients = LinkedHashMap<String, OkHttpClient>(8, 0.75f, true)
  private val dispatcher = Dispatcher()
  private var closed = false

  @Synchronized
  fun client(spki: String, timeoutMs: Double): OkHttpClient {
    if (closed) throw NasoLinkException(NasoLinkError.NETWORK)
    val timeout = integerArgument(timeoutMs, Int.MAX_VALUE.toLong())
    requireArgument(timeout > 0)
    val base = clients[spki] ?: create(spki).also {
      clients[spki] = it
      if (clients.size > 8) {
        val iterator = clients.entries.iterator()
        iterator.next().value.connectionPool.evictAll()
        iterator.remove()
      }
    }
    return base.newBuilder()
      .callTimeout(timeout, TimeUnit.MILLISECONDS)
      .connectTimeout(timeout, TimeUnit.MILLISECONDS)
      .readTimeout(timeout, TimeUnit.MILLISECONDS)
      .writeTimeout(timeout, TimeUnit.MILLISECONDS)
      .build()
  }

  private fun create(spki: String): OkHttpClient {
    val trustManager = PinnedTrustManager(spki)
    val sslContext = SSLContext.getInstance("TLS")
    sslContext.init(null, arrayOf(trustManager), null)
    return OkHttpClient.Builder()
      .dispatcher(dispatcher)
      .sslSocketFactory(sslContext.socketFactory, trustManager)
      .connectionSpecs(listOf(ConnectionSpec.Builder(ConnectionSpec.MODERN_TLS).tlsVersions(TlsVersion.TLS_1_3).build()))
      .protocols(listOf(Protocol.HTTP_1_1))
      // Protokol §2.3: IP bağlantısında SAN eşleşmesi aranmaz; kimlik SPKI ile doğrulanır.
      // IP URL'si yerel ad çözümlemesi gerektirmez; sunucu SNI ve Host değerini kısıtlamaz.
      .hostnameVerifier { _, session ->
        try {
          val leaf = session.peerCertificates.firstOrNull() as? X509Certificate
          leaf != null && trustManager.matches(leaf)
        } catch (_: SSLPeerUnverifiedException) {
          false
        }
      }
      .followRedirects(false)
      .followSslRedirects(false)
      .retryOnConnectionFailure(false)
      .proxy(Proxy.NO_PROXY)
      .build()
  }

  @Synchronized
  fun close() {
    closed = true
    dispatcher.cancelAll()
    clients.values.forEach {
      it.connectionPool.evictAll()
    }
    dispatcher.executorService.shutdown()
    clients.clear()
  }
}
