package com.nasoframe.capture.naso

import com.google.zxing.BarcodeFormat
import com.google.zxing.qrcode.QRCodeWriter
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class QrDecoderTest {
  @Test fun qrMetniCozulur() {
    val text = "nasoframe://pair?test=ornek"
    val matrix = QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, 256, 256)
    val pixels = IntArray(matrix.width * matrix.height) { index ->
      if (matrix[index % matrix.width, index / matrix.width]) 0xff000000.toInt() else 0xffffffff.toInt()
    }
    assertEquals(text, QrDecoder.decodePixels(matrix.width, matrix.height, pixels))
  }

  @Test fun qrOlmayanGoruntuNullDoner() {
    assertNull(QrDecoder.decodePixels(128, 128, IntArray(128 * 128) { 0xffffffff.toInt() }))
  }
}
