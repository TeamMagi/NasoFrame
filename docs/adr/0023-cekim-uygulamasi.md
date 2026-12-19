# 0023 — Çekim uygulaması kararları

- Durum: önerildi
- Tarih: 2026-12-19
- Karar verenler: Sadık (SAD-7)

## Bağlam

ADR 0015, telefondan yerel ağ üzerinden eşleştirme ve devam ettirilebilir medya yüklemesini tanımlar. Bu ADR, çekim uygulamasının kamera, güvenli taşıma, yerel dosyalar ve yükleme kuyruğu seçimlerini belirler. Uygulama React Native 0.89.1 ve React Native’in yeni mimarisini kullanır; kamera için VisionCamera 5.2.5 seçilmiştir. VisionCamera 5 Android’de QR çözmediğinden QR içeriği Android’de yerel ZXing core 3.5.3 ile çözülür. Bu bileşenin Apache-2.0 lisans kaydı `docs/LISANS_KAYDI.md` içinde mevcuttur.

## Karar

- Eşleştirme QR’sındaki `spki` değeri, yaprak sertifikanın DER SubjectPublicKeyInfo verisinin SHA-256 özetiyle karşılaştırılır. React Native HTTP istemcisinin TLS doğrulaması bu sabitlemeyi sağlayamadığından Android’de Kotlin ve OkHttp kullanan yerel modül yazılır. Modül sistem güven deposunu kullanmaz; karşılaştırma sabit zamanlı yapılır, yalnız TLS 1.3 kabul edilir ve HTTP yönlendirmeleri izlenmez. Dosya parçaları belleğe alınmadan doğrudan dosyadan akıtılır.
- Eşleştirme belirteci Keychain/Keystore’da `WHEN_UNLOCKED_THIS_DEVICE_ONLY` erişim sınıfıyla saklanır. Belirteç ve eşleştirme kodu arayüz durumuna konmaz. Bekleyen eşleştirme durumu en fazla 10 dakika yoklanır.
- Yükleme kuyruğu kalıcıdır ve atomik dosya güncellemeleriyle tutulur. Sunucuda devamı `capture_id` üzerinden bulunur. 5xx ve 507 geçici hatadır; başarısız bir öğe sonraki öğelerin kuyruğa alınmasını veya yüklenmesini engellemez.
- Çekim dosyaları galeriye aktarılmaz; sunucu `complete` yanıtı verdikten sonra yerel kopya silinir. Android etkinliğinde `FLAG_SECURE` kullanılır ve uygulama yedeği `allowBackup=false` ile kapatılır.

## Sonuçlar

- Telefon protokolünde klinik kullanıcı girişi ile hasta/seans listesi ve seçimi yoktur. Ürün planı §5.1.1 bunları istediğinden, bu akış SAM-13/SAM-16 ile birlikte karara bağlanmalıdır. Şimdilik `capture_id` telefonun ürettiği çekim kimliğidir.
- Canlı yüz noktaları (MediaPipe) ve galeriden medya seçimi sonraki adımdır.
- iOS yerel taşıma modülü Swift ile henüz yazılmamıştır; bu Windows makinesinde iOS derlemesi yapılamaz. Gerçek cihaz doğrulaması ORT-6 kapsamındadır.
- Bu makinede Android derlemesi, kullanıcı yolundaki ASCII dışı karakterler nedeniyle kaynakları ASCII adlı bir klasöre aynalayarak yapılmaktadır. `android.overridePathCheck` yeterli olmamıştır; derleme prefab Gradle önbelleğinin yolunda başarısız olmaktadır.

## Değerlendirilen alternatifler

- Expo: Yerel güvenli taşıma modülü için yine development build gerekir; seçilen React Native yapısına ek bir yarar sağlamaz.
- WebView/PWA: gerekli kamera akışını ve TLS sertifika sabitlemesini sağlamaz.
- mTLS: telefona ek yerel modül gerektirir; ADR 0015 bu seçeneği reddetmiştir.
