package com.nasoframe.capture.naso

import java.io.File
import java.io.IOException
import java.io.RandomAccessFile
import java.nio.file.Files
import org.junit.Assert.*
import org.junit.Assume.assumeNoException
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import okio.Buffer

class NasoLinkFilesTest {
  @get:Rule val temporary = TemporaryFolder()

  private fun storage(): NasoLinkFiles = NasoLinkFiles(
    File(temporary.root, "cache").apply { mkdirs() },
    File(temporary.root, "files").apply { mkdirs() },
  )

  @Test
  fun namesAllowOnlyTheSpecifiedAlphabetAndNoTraversal() {
    for (name in listOf("queue.json", "pairing-01_v2.txt", ".state", "a..b")) {
      assertTrue(name, NasoLinkFiles.validName(name))
    }
    for (name in listOf("", ".", "..", "../queue", "a/b", "a\\b", "A.json", "ş.json", "a\u0000b", "a".repeat(256))) {
      assertFalse(name, NasoLinkFiles.validName(name))
    }
  }

  @Test
  fun privateFilesAcceptCacheFilesAndFileUris() {
    val storage = storage()
    val cache = File(temporary.root, "cache/photo.jpg")
    val data = File(temporary.root, "cache/captures/video.mp4")
    assertEquals(cache.canonicalFile, storage.privateFile(cache.path))
    assertEquals(data.canonicalFile, storage.privateFile(data.toURI().toString()))
  }

  @Test
  fun mediaOperationsRejectAppStateAndFilesOutsideCaptureCache() {
    val storage = storage()
    storage.write("upload-queue-v1.json", "synthetic queue")
    val queue = File(temporary.root, "files/naso/upload-queue-v1.json")
    val other = File(temporary.root, "files/preferences.json").apply { writeText("synthetic preferences") }
    for (file in listOf(queue, other)) {
      for (path in listOf(file.path, file.toURI().toString())) {
        val operations: List<() -> Any> = listOf(
          { storage.existingFile(path) }, // uploadRange bu doğrulamayı kullanır.
          { storage.sha256(path) },
          { storage.size(path) },
          { storage.delete(path) },
        )
        for (operation in operations) {
          assertEquals(NasoLinkError.INVALID_ARGUMENT, assertThrows(NasoLinkException::class.java) {
            operation()
          }.code)
        }
      }
      assertTrue(file.exists())
    }
    assertEquals("synthetic queue", storage.read("upload-queue-v1.json"))
  }

  @Test
  fun appStateIsExplicitlyRejectedEvenIfCacheRootContainsFilesDirectory() {
    val storage = NasoLinkFiles(temporary.root, File(temporary.root, "files"))
    storage.write("queue.json", "synthetic queue")
    val queue = File(temporary.root, "files/naso/queue.json")
    assertEquals(NasoLinkError.INVALID_ARGUMENT, assertThrows(NasoLinkException::class.java) {
      storage.existingFile(queue.path)
    }.code)
    assertEquals(NasoLinkError.INVALID_ARGUMENT, assertThrows(NasoLinkException::class.java) {
      storage.delete(queue.path)
    }.code)
    assertEquals("synthetic queue", storage.read("queue.json"))
  }

  @Test
  fun outsideRootsTraversalAndPrefixSiblingAreRejected() {
    val storage = storage()
    for (path in listOf(
      File(temporary.root, "outside.jpg").path,
      File(temporary.root, "files-other/photo.jpg").path,
      File(temporary.root, "cache/../outside.jpg").path,
      File(temporary.root, "files").path,
      "relative.jpg", "file://remote/photo.jpg", "file:/photo.jpg?query=1",
    )) {
      assertEquals(path, NasoLinkError.INVALID_ARGUMENT, assertThrows(NasoLinkException::class.java) {
        storage.privateFile(path)
      }.code)
    }
  }

  @Test
  fun symlinkOutsidePrivateRootIsRejectedWhenSupported() {
    val storage = storage()
    val outside = temporary.newFile("outside.jpg")
    val link = File(temporary.root, "cache/link.jpg")
    try {
      Files.createSymbolicLink(link.toPath(), outside.toPath())
    } catch (error: IOException) {
      assumeNoException(error)
      return
    } catch (error: UnsupportedOperationException) {
      assumeNoException(error)
      return
    }
    assertEquals(NasoLinkError.INVALID_ARGUMENT, assertThrows(NasoLinkException::class.java) {
      storage.delete(link.path)
    }.code)
    assertTrue(outside.exists())
  }

  @Test
  fun sha256StreamsFileAndReturnsLowercaseHex() {
    val storage = storage()
    val file = File(temporary.root, "cache/abc").apply { writeText("abc") }
    assertEquals("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", storage.sha256(file.path))
    assertEquals(3L, storage.size(file.path))
  }

  @Test
  fun deletionIsIdempotentAndDoesNotDeleteDirectories() {
    val storage = storage()
    val file = File(temporary.root, "cache/photo").apply { writeText("synthetic") }
    assertTrue(storage.delete(file.path))
    assertFalse(storage.delete(file.path))
    val directory = File(temporary.root, "cache/nested").apply { mkdirs() }
    assertEquals(NasoLinkError.INVALID_ARGUMENT, assertThrows(NasoLinkException::class.java) {
      storage.delete(directory.path)
    }.code)
    assertTrue(directory.isDirectory)
  }

  @Test
  fun appFilesUseNasoDirectoryAndLeaveNoTemporaryFile() {
    val storage = storage()
    assertNull(storage.read("state.json"))
    val text = "{\"durum\":\"çekim hazır\"}"
    storage.write("state.json", text)
    assertEquals(text, storage.read("state.json"))
    val directory = File(temporary.root, "files/naso")
    assertEquals(listOf("state.json"), directory.list()!!.toList())
    assertEquals(text, File(directory, "state.json").readText(Charsets.UTF_8))
    assertThrows(NasoLinkException::class.java) { storage.write("../outside", "x") }
    assertThrows(NasoLinkException::class.java) { storage.read("../outside") }
  }

  @Test
  fun rangeBodySendsExactlyOffsetAndLength() {
    val file = temporary.newFile().apply { writeBytes(ByteArray(40_000) { (it % 251).toByte() }) }
    val body = RangeRequestBody(file, 8_190, 20_000)
    val sink = Buffer()
    body.writeTo(sink)
    assertEquals(20_000L, body.contentLength())
    assertArrayEquals(file.readBytes().copyOfRange(8_190, 28_190), sink.readByteArray())
    assertNull(body.contentType())
  }

  @Test
  fun finalByteAndWholeFileRangesAreExact() {
    val file = temporary.newFile().apply { writeBytes(byteArrayOf(10, 20, 30)) }
    val final = Buffer()
    RangeRequestBody(file, 2, 1).writeTo(final)
    assertArrayEquals(byteArrayOf(30), final.readByteArray())
    val entire = Buffer()
    RangeRequestBody(file, 0, 3).writeTo(entire)
    assertArrayEquals(file.readBytes(), entire.readByteArray())
  }

  @Test
  fun invalidAndOverflowingRangesAreRejected() {
    val file = temporary.newFile().apply { writeBytes(ByteArray(100)) }
    for ((offset, length) in listOf(-1L to 1L, 0L to 0L, 99L to 2L, 101L to 1L, Long.MAX_VALUE to 1L, 1L to Long.MAX_VALUE, 0L to 4_194_305L)) {
      assertEquals(NasoLinkError.INVALID_ARGUMENT, assertThrows(NasoLinkException::class.java) {
        RangeRequestBody(file, offset, length)
      }.code)
    }
  }

  @Test
  fun rangeIsRevalidatedIfFileIsTruncatedBeforeSending() {
    val file = temporary.newFile().apply { writeBytes(ByteArray(100)) }
    val body = RangeRequestBody(file, 10, 90)
    RandomAccessFile(file, "rw").use { it.setLength(50) }
    assertThrows(NasoLinkException::class.java) { body.writeTo(Buffer()) }
  }

  @Test
  fun javascriptNumbersMustBeSafeNonnegativeIntegers() {
    assertEquals(9_007_199_254_740_991L, integerArgument(9_007_199_254_740_991.0))
    for (value in listOf(-1.0, 0.1, Double.NaN, Double.POSITIVE_INFINITY, 9_007_199_254_740_992.0)) {
      assertEquals(NasoLinkError.INVALID_ARGUMENT, assertThrows(NasoLinkException::class.java) {
        integerArgument(value)
      }.code)
    }
  }
}
