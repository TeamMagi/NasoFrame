package com.nasoframe.capture.naso

import java.io.File
import java.io.FileOutputStream
import java.net.URI
import java.security.MessageDigest

internal class NasoLinkFiles(private val cacheDir: File, private val filesDir: File) {
  fun privateFile(path: String): File {
    requireArgument(path.isNotEmpty() && '\u0000' !in path)
    val file = if (path.startsWith("file:")) {
      val uri = URI(path)
      requireArgument(uri.scheme == "file" && uri.authority == null && uri.query == null && uri.fragment == null)
      File(uri)
    } else {
      File(path)
    }
    requireArgument(file.isAbsolute)
    val canonical = file.canonicalFile
    // VisionCamera geçici çekimleri cacheDir altına yazar; uygulama kayıtları medya değildir.
    val appDirectory = File(filesDir, "naso").canonicalFile
    requireArgument(canonical != appDirectory && !isBelow(canonical, appDirectory))
    requireArgument(isBelow(canonical, cacheDir.canonicalFile))
    return canonical
  }

  fun existingFile(path: String): File = privateFile(path).also {
    if (!it.isFile) throw NasoLinkException(NasoLinkError.IO)
  }

  fun sha256(path: String): String {
    val digest = MessageDigest.getInstance("SHA-256")
    existingFile(path).inputStream().buffered().use { input ->
      val buffer = ByteArray(DEFAULT_BUFFER_SIZE)
      while (true) {
        val count = input.read(buffer)
        if (count < 0) break
        digest.update(buffer, 0, count)
      }
    }
    return hex(digest.digest())
  }

  fun size(path: String): Long = existingFile(path).length()

  fun delete(path: String): Boolean {
    val file = privateFile(path)
    if (!file.exists()) return false
    requireArgument(file.isFile)
    if (!file.delete()) throw NasoLinkException(NasoLinkError.IO)
    return true
  }

  @Synchronized
  fun read(name: String): String? {
    val file = appFile(name)
    if (!file.exists()) return null
    if (!file.isFile) throw NasoLinkException(NasoLinkError.IO)
    return file.readText(Charsets.UTF_8)
  }

  @Synchronized
  fun write(name: String, text: String) {
    val destination = appFile(name)
    val directory = destination.parentFile!!
    if (!directory.isDirectory && !directory.mkdirs()) throw NasoLinkException(NasoLinkError.IO)
    val temporary = File.createTempFile(".naso-", ".tmp", directory)
    try {
      FileOutputStream(temporary).use { output ->
        output.write(text.toByteArray(Charsets.UTF_8))
        output.fd.sync()
      }
      // Aynı dizindeki POSIX rename, mevcut dosyayı atomik olarak değiştirir.
      if (!temporary.renameTo(destination)) throw NasoLinkException(NasoLinkError.IO)
    } finally {
      if (temporary.exists()) temporary.delete()
    }
  }

  private fun appFile(name: String): File {
    requireArgument(validName(name))
    val root = filesDir.canonicalFile
    val directory = File(root, "naso").canonicalFile
    requireArgument(isBelow(directory, root))
    val file = File(directory, name).canonicalFile
    requireArgument(file.parentFile == directory)
    return file
  }

  companion object {
    fun validName(name: String): Boolean =
      name.length in 1..255 && name != "." && name != ".." && name.matches(Regex("[a-z0-9_.-]+"))

    private fun isBelow(file: File, root: File): Boolean = file.path.startsWith(root.path + File.separator)

    fun hex(bytes: ByteArray): String {
      val digits = "0123456789abcdef"
      return buildString(bytes.size * 2) {
        for (byte in bytes) {
          val value = byte.toInt() and 0xff
          append(digits[value ushr 4])
          append(digits[value and 15])
        }
      }
    }
  }
}
