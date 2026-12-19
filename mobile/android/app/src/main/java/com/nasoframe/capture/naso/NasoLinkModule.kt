package com.nasoframe.capture.naso

import com.facebook.react.bridge.Arguments
import com.facebook.react.bridge.Promise
import com.facebook.react.bridge.ReactApplicationContext
import com.facebook.react.bridge.ReadableMap
import com.facebook.react.bridge.ReadableType
import com.facebook.react.bridge.WritableMap
import com.facebook.react.module.annotations.ReactModule
import java.security.SecureRandom
import java.util.Locale
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.Request
import okhttp3.RequestBody
import okhttp3.RequestBody.Companion.toRequestBody

@ReactModule(name = NasoLinkModule.NAME)
class NasoLinkModule(context: ReactApplicationContext) : NativeNasoLinkSpec(context) {
  private val executor = Executors.newFixedThreadPool(4)
  private val clients = NasoLinkClients()
  private val files = NasoLinkFiles(context.cacheDir, context.filesDir)
  private val random = SecureRandom()
  @Volatile private var invalidated = false

  override fun getName(): String = NAME

  override fun request(
    method: String, url: String, headers: ReadableMap, body: String?, spki: String,
    timeoutMs: Double, promise: Promise,
  ) = execute(promise, NasoLinkError.NETWORK) {
    val requestBody = body?.toRequestBody(null)
      ?: if (method in listOf("POST", "PUT", "PATCH", "PROPPATCH", "REPORT")) ByteArray(0).toRequestBody(null) else null
    send(method, url, headers, requestBody, spki, timeoutMs)
  }

  override fun uploadRange(
    url: String, headers: ReadableMap, path: String, offset: Double, length: Double,
    spki: String, timeoutMs: Double, promise: Promise,
  ) = execute(promise, NasoLinkError.NETWORK) {
    val file = try {
      files.existingFile(path)
    } catch (error: NasoLinkException) {
      throw error
    } catch (error: java.io.IOException) {
      throw NasoLinkException(NasoLinkError.IO)
    }
    val body = RangeRequestBody(file, integerArgument(offset), integerArgument(length, RangeRequestBody.MAX_CHUNK_SIZE))
    send("PATCH", url, headers, body, spki, timeoutMs)
  }

  override fun sha256File(path: String, promise: Promise) = execute(promise) { files.sha256(path) }

  override fun fileSize(path: String, promise: Promise) = execute(promise) { files.size(path).toDouble() }

  override fun deleteFile(path: String, promise: Promise) = execute(promise) { files.delete(path) }

  override fun decodeQr(path: String, promise: Promise) = execute(promise) {
    val file = files.existingFile(path)
    try {
      QrDecoder.decodeFile(file)
    } finally {
      if (file.exists() && !file.delete()) throw NasoLinkException(NasoLinkError.IO)
    }
  }

  override fun readAppFile(name: String, promise: Promise) = execute(promise) { files.read(name) }

  override fun writeAppFile(name: String, text: String, promise: Promise) = execute(promise) {
    files.write(name, text)
    null
  }

  override fun randomHex(bytes: Double, promise: Promise) = execute(promise) {
    val count = integerArgument(bytes, 65_536).toInt()
    requireArgument(count > 0)
    val buffer = ByteArray(count)
    random.nextBytes(buffer)
    NasoLinkFiles.hex(buffer)
  }

  private fun send(
    method: String, url: String, headers: ReadableMap, body: RequestBody?, spki: String,
    timeoutMs: Double,
  ): WritableMap {
    val address = url.toHttpUrl()
    requireArgument(address.isHttps && address.username.isEmpty() && address.password.isEmpty() && address.fragment == null)
    val builder = Request.Builder().url(address).method(method, body)
    val keys = headers.keySetIterator()
    while (keys.hasNextKey()) {
      val name = keys.nextKey()
      requireArgument(headers.getType(name) == ReadableType.String)
      builder.addHeader(name, headers.getString(name)!!)
    }
    val client = clients.client(spki, timeoutMs)
    val call = client.newCall(builder.build())
    if (invalidated) throw NasoLinkException(NasoLinkError.NETWORK)
    return call.execute().use { response ->
      val responseHeaders = Arguments.createMap()
      for (name in response.headers.names()) {
        responseHeaders.putString(name.lowercase(Locale.ROOT), response.headers.values(name).joinToString(", "))
      }
      Arguments.createMap().apply {
        putInt("status", response.code)
        putMap("headers", responseHeaders)
        putString("body", response.body?.string() ?: "")
      }
    }
  }

  private fun execute(promise: Promise, fallback: NasoLinkError = NasoLinkError.IO, block: () -> Any?) {
    try {
      executor.execute {
        try {
          if (invalidated) throw NasoLinkException(NasoLinkError.NETWORK)
          promise.resolve(block())
        } catch (error: Exception) {
          val code = NasoLinkError.classify(error, fallback).name
          // Ham hata, yol, parmak izi ve belirteç JS hata mesajına veya loglara aktarılmaz.
          promise.reject(code, code)
        }
      }
    } catch (_: RejectedExecutionException) {
      promise.reject("NETWORK", "NETWORK")
    }
  }

  override fun invalidate() {
    invalidated = true
    clients.close()
    executor.shutdown()
    super.invalidate()
  }

  companion object {
    const val NAME = "NasoLink"
  }
}
