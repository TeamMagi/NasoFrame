package com.nasoframe.capture.naso

import java.io.InterruptedIOException
import java.io.IOException
import java.net.SocketTimeoutException
import java.net.URISyntaxException

internal enum class NasoLinkError {
  NETWORK, PIN_MISMATCH, TIMEOUT, IO, INVALID_ARGUMENT;

  companion object {
    fun classify(error: Exception, fallback: NasoLinkError): NasoLinkError {
      val causes = generateSequence<Throwable>(error) { it.cause }.take(16).toList()
      if (causes.any { it is PinMismatchException }) return PIN_MISMATCH
      causes.filterIsInstance<NasoLinkException>().firstOrNull()?.let { return it.code }
      if (causes.any { it is SocketTimeoutException || it is InterruptedIOException }) return TIMEOUT
      if (error is IllegalArgumentException || error is SecurityException || error is URISyntaxException) return INVALID_ARGUMENT
      return fallback
    }
  }
}

internal class NasoLinkException(val code: NasoLinkError) : IOException(code.name)

internal fun requireArgument(condition: Boolean) {
  if (!condition) throw NasoLinkException(NasoLinkError.INVALID_ARGUMENT)
}

internal fun integerArgument(value: Double, maximum: Long = 9_007_199_254_740_991L): Long {
  requireArgument(value.isFinite() && value >= 0 && value <= maximum.toDouble())
  val result = value.toLong()
  requireArgument(result.toDouble() == value)
  return result
}
