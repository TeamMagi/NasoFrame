package com.nasoframe.capture.naso

import java.io.File
import java.io.IOException
import java.io.RandomAccessFile
import okhttp3.MediaType
import okhttp3.RequestBody
import okio.BufferedSink

internal class RangeRequestBody(
  private val file: File,
  private val offset: Long,
  private val length: Long,
) : RequestBody() {
  init {
    requireArgument(offset >= 0 && length in 1..MAX_CHUNK_SIZE)
    validateSize(file.length())
  }

  override fun contentType(): MediaType? = null

  override fun contentLength(): Long = length

  override fun writeTo(sink: BufferedSink) {
    val input = fileOperation { RandomAccessFile(file, "r") }
    input.use {
      validateSize(fileOperation { input.length() })
      fileOperation { input.seek(offset) }
      val buffer = ByteArray(DEFAULT_BUFFER_SIZE)
      var remaining = length
      while (remaining > 0) {
        val count = fileOperation { input.read(buffer, 0, minOf(remaining, buffer.size.toLong()).toInt()) }
        if (count <= 0) throw NasoLinkException(NasoLinkError.IO)
        sink.write(buffer, 0, count)
        remaining -= count
      }
    }
  }

  private fun validateSize(size: Long) {
    requireArgument(offset <= size && length <= size - offset)
  }

  private fun <T> fileOperation(block: () -> T): T = try {
    block()
  } catch (_: IOException) {
    throw NasoLinkException(NasoLinkError.IO)
  }

  companion object {
    const val MAX_CHUNK_SIZE = 4_194_304L
  }
}
