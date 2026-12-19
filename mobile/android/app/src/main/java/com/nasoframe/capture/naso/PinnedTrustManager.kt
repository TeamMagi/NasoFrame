package com.nasoframe.capture.naso

import java.security.MessageDigest
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import javax.net.ssl.X509TrustManager
import okio.ByteString.Companion.decodeBase64
import okio.ByteString.Companion.toByteString

internal class PinMismatchException : CertificateException("PIN_MISMATCH")

internal class PinnedTrustManager(spki: String) : X509TrustManager {
  private val expectedDigest: ByteArray

  init {
    val decoded = spki.decodeBase64()
    requireArgument(decoded != null && decoded.size == 32 && decoded.base64() == spki)
    expectedDigest = decoded!!.toByteArray()
  }

  fun matches(certificate: X509Certificate): Boolean =
    MessageDigest.isEqual(expectedDigest, digest(certificate))

  override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?) {
    // TLS motoru CertificateVerify imzasını denetler; güven kaynağı yalnız sabitlenen SPKI'dir.
    if (chain.isNullOrEmpty() || !matches(chain[0])) throw PinMismatchException()
  }

  override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?) {
    throw CertificateException("INVALID_ARGUMENT")
  }

  override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()

  companion object {
    private fun digest(certificate: X509Certificate): ByteArray =
      MessageDigest.getInstance("SHA-256").digest(certificate.publicKey.encoded)

    fun fingerprint(certificate: X509Certificate): String = digest(certificate).toByteString().base64()
  }
}
