package com.nasoframe.capture.naso

import java.io.IOException
import java.net.SocketTimeoutException
import java.lang.reflect.Proxy
import java.security.MessageDigest
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate
import java.util.Base64
import javax.net.ssl.SSLHandshakeException
import javax.net.ssl.SSLSession
import okhttp3.Protocol
import okhttp3.TlsVersion
import org.junit.Assert.*
import org.junit.Test

class NasoLinkSecurityTest {
  private fun certificate(): X509Certificate =
    javaClass.getResourceAsStream("/naso-test.pem")!!.use {
      CertificateFactory.getInstance("X.509").generateCertificate(it) as X509Certificate
    }

  @Test
  fun fingerprintIsKnownSpkiSha256InStandardBase64() {
    val leaf = certificate()
    // Fikstür yalnız sentetik açık sertifikadır; özel anahtar saklanmaz.
    leaf.verify(leaf.publicKey)
    assertEquals(EXPECTED_PIN, PinnedTrustManager.fingerprint(leaf))
    val certificateHash = Base64.getEncoder().encodeToString(MessageDigest.getInstance("SHA-256").digest(leaf.encoded))
    assertNotEquals(certificateHash, EXPECTED_PIN)
  }

  @Test
  fun matchingSelfSignedLeafIsAcceptedWithoutSystemIssuers() {
    val manager = PinnedTrustManager(EXPECTED_PIN)
    manager.checkServerTrusted(arrayOf(certificate()), "RSA")
    assertEquals(0, manager.acceptedIssuers.size)
  }

  @Test
  fun mismatchedPinIsRejected() {
    val manager = PinnedTrustManager(OTHER_PIN)
    assertThrows(PinMismatchException::class.java) {
      manager.checkServerTrusted(arrayOf(certificate()), "RSA")
    }
    assertFalse(manager.matches(certificate()))
  }

  @Test
  fun emptyChainIsRejected() {
    assertThrows(PinMismatchException::class.java) {
      PinnedTrustManager(EXPECTED_PIN).checkServerTrusted(emptyArray(), "RSA")
    }
  }

  @Test
  fun malformedOrNonCanonicalPinsAreInvalidArguments() {
    for (pin in listOf("", "sha256/$EXPECTED_PIN", EXPECTED_PIN.dropLast(1), "$EXPECTED_PIN\n", OTHER_PIN.replace('A', '_'))) {
      val error = assertThrows(NasoLinkException::class.java) { PinnedTrustManager(pin) }
      assertEquals(NasoLinkError.INVALID_ARGUMENT, error.code)
    }
  }

  @Test
  fun clientsUseTls13OnlyAndDoNotFollowRedirectsOrRetry() {
    val cache = NasoLinkClients()
    try {
      val client = cache.client(EXPECTED_PIN, 1_234.0)
      assertEquals(listOf(TlsVersion.TLS_1_3), client.connectionSpecs.single().tlsVersions)
      assertEquals(listOf(Protocol.HTTP_1_1), client.protocols)
      assertFalse(client.followRedirects)
      assertFalse(client.followSslRedirects)
      assertFalse(client.retryOnConnectionFailure)
      assertEquals(1_234L, client.callTimeoutMillis.toLong())
      assertEquals(1_234, client.connectTimeoutMillis)
      assertEquals(1_234, client.readTimeoutMillis)
      assertEquals(1_234, client.writeTimeoutMillis)
    } finally {
      cache.close()
    }
  }

  @Test
  fun cacheReusesPoolForSamePinAndAppliesEachCallsTimeout() {
    val cache = NasoLinkClients()
    try {
      val first = cache.client(EXPECTED_PIN, 1_000.0)
      val second = cache.client(EXPECTED_PIN, 2_000.0)
      val other = cache.client(OTHER_PIN, 1_000.0)
      assertSame(first.connectionPool, second.connectionPool)
      assertNotSame(first.connectionPool, other.connectionPool)
      assertEquals(1_000, first.readTimeoutMillis)
      assertEquals(2_000, second.readTimeoutMillis)
    } finally {
      cache.close()
    }
  }

  @Test
  fun ipHostnameVerificationStillRequiresThePinnedLeaf() {
    val leaf = certificate()
    val session = Proxy.newProxyInstance(
      SSLSession::class.java.classLoader, arrayOf(SSLSession::class.java),
    ) { _, method, _ ->
      if (method.name == "getPeerCertificates") arrayOf(leaf) else null
    } as SSLSession
    val cache = NasoLinkClients()
    try {
      assertTrue(cache.client(EXPECTED_PIN, 1_000.0).hostnameVerifier.verify("192.168.1.24", session))
      assertFalse(cache.client(OTHER_PIN, 1_000.0).hostnameVerifier.verify("192.168.1.24", session))
    } finally {
      cache.close()
    }
  }

  @Test
  fun zeroFractionalAndInfiniteTimeoutsAreRejected() {
    val cache = NasoLinkClients()
    try {
      for (timeout in listOf(0.0, -1.0, 1.5, Double.NaN, Double.POSITIVE_INFINITY)) {
        assertEquals(NasoLinkError.INVALID_ARGUMENT, assertThrows(NasoLinkException::class.java) {
          cache.client(EXPECTED_PIN, timeout)
        }.code)
      }
    } finally {
      cache.close()
    }
  }

  @Test
  fun pinFailureSurvivesTlsExceptionWrapping() {
    val wrapped = SSLHandshakeException("sentetik").apply { initCause(PinMismatchException()) }
    assertEquals(NasoLinkError.PIN_MISMATCH, NasoLinkError.classify(wrapped, NasoLinkError.NETWORK))
    assertEquals(NasoLinkError.TIMEOUT, NasoLinkError.classify(SocketTimeoutException(), NasoLinkError.NETWORK))
    assertEquals(NasoLinkError.IO, NasoLinkError.classify(NasoLinkException(NasoLinkError.IO), NasoLinkError.NETWORK))
    assertEquals(NasoLinkError.NETWORK, NasoLinkError.classify(IOException(), NasoLinkError.NETWORK))
  }

  companion object {
    const val EXPECTED_PIN = "iQMrUgZyGVHxhzdwKZ1GMk+7JZVKaTrD5XXitnX+6/s="
    const val OTHER_PIN = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="
  }
}
