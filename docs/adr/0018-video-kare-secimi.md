# ADR 0018 — Videodan kare seçimi

Durum önerildi. Görev SAM-14.

Fotoğraf alımı mevcut akışını korur. Algılama aşaması, geçerli fotoğraflarla karşılanan görünümleri belirler. Kalan görünümler için video boyunca hızlı kipte en fazla 12, yüksek kalite kipinde en fazla 24 zaman noktası örneklenir. Aday kareler birer birer işlenir. Tek yüz, SAM-11 kalite eşikleri ve uygun baş açısı gerekir. Yaklaşık ±20° ve ±65° hedeflerine yakın, dik ve keskin kareler seçilir.

Windows Media Foundation ve macOS AVFoundation sıkıştırılmış klibi doğrulanmış dosya deposundan belleğe alır ve video yönünü uygular. İşleme sınırı klip başına 128 MiB ve kare başına en fazla 4096×2160 pikseldir. `FrameSource::VideoFrame` ve kaynak video kimliği mevcut çekim sözleşmesinde kullanılır. Seçilen karenin zaman damgası ve yönü düzeltilmiş RGB8 verisi, sonraki aşamalar için serileştirilmeyen çıktıda tutulur.

Sentetik H.264 sınama klibi dört renkli bölge ve 90° görüntüleme dönüşümü içerir. Yerleşik çözümleme sınaması her platformda boyutu, renklerin dönüşünü ve kare sırasını kontrol eder. Açı seçimi ayrıca sentetik açı değerleriyle sınanır. [Media Foundation yön özniteliği](https://learn.microsoft.com/en-us/windows/win32/medfound/mf-mt-video-rotation) · [AVFoundation kare üretimi](https://developer.apple.com/documentation/avfoundation/avassetimagegenerator)
