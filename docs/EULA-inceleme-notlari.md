# EULA taslağı: hukuk incelemesi için notlar

Bu not, [EULA taslağını](EULA.md) inceleyecek avukata teknik gerçekleri ve açık soruları vermek
için yazıldı. **Hukuki görüş değildir**; madde numaraları ve kanun atıfları mühendislik tarafından
yön göstermek için verilmiştir, doğrulanmaları gerekir. Taslak hukuk incelemesinden geçmeden
dağıtılmaz; bu not da bu incelemenin yerine geçmez.

## 1. Ürün ve veri akışı (hukuken önemli teknik gerçekler)

- NasoFrame, klinik personelinin telefonla çektiği fotoğraf/videodan kişiye özel 3B baş modeli
  üretip burun biçimini simüle ettiği masaüstü yazılımıdır (Windows/macOS). Müşteriler estetik/plastik
  cerrahi ve KBB klinikleridir (B2B); hekim konsültasyonda simülasyonu hastayla birlikte yapar ve
  hastaya rapor verir. Hastanın uygulamaya erişimi yoktur. Klinik karar kullanıcıya aittir.
- **Hasta verisi kliniğin bilgisayarında kalır** ve şifreli depolanır. Lisans, güncelleme ve
  çökme bildirimi hizmetlerine hasta fotoğrafı, taraması veya klinik kayıt gönderilmez.
- Lisans sunucusu yalnız lisans verisini işler: klinik adı, lisans kimliği, koltuk sayısı ve süresi,
  kurulum açık anahtarı (özeti) ve etkinleştirme/yenileme zamanları. Bağlantı kaynağı IP'sinin
  kalıcı saklanıp saklanmadığı işletimde ayrıca doğrulanmalıdır. Klinik adı gerçek kişi adı
  olabilir (serbest hekim); bu durumda kişisel veridir.
- Çökme bildirimi yalnız uygulama sürümü ve platformu taşır ve **kullanıcı onayıyla** gönderilir.
- Lisansla bağlı model anahtarı: yetki en çok 30 gün (ve lisans süresi kadar) çevrimdışı çalışır;
  iptal edilen lisans, elindeki yetkinin süresi dolana dek çalışabilir.
- Kendi geliştirdiğimiz yapay zekâ modelleri şifreli dağıtılır ve yalnız yetkili uygulama çalışırken
  bellekte çözülür. Bu bir caydırıcıdır, kesin koruma değildir (EULA §5).
- Üçüncü taraf bileşenler: FLAME 2023 Open (CC-BY-4.0 tabanlı Open Model License; şifrelenmez),
  MediaPipe tabanlı yüz bulucu ve landmark modelleri (Apache-2.0; bkz. [ADR 0021](adr/0021-gomulu-ucuncu-taraf-modeller.md)),
  ONNX Runtime ve çok sayıda açık kaynak kütüphane ([lisans kaydı](LISANS_KAYDI.md)).

## 2. Avukata sorular

### §3 Korunan modeller (tersine mühendislik yasağı)

- Yasak, bilgisayar programlarına tanınan yasal kullanıcı haklarıyla (ör. birlikte çalışabilirlik
  için geri derleme istisnaları; FSEK'in ilgili hükümleri) çelişir mi? Model ağırlıkları bu rejime
  girer mi, yoksa farklı korunur mu (telif, veri tabanı hakkı, ticari sır)?
- "Türev model eğitimi" yasağı (ağırlıkları veya çıktılarını başka modelin eğitiminde kullanma)
  hangi ölçüde geçerli ve uygulanabilir?
- Yasağın yalnız `encrypted: true` kendi modellerimizle sınırlandırılması yeterince net mi?

### §4 Üçüncü taraf lisanslar

- FLAME 2023 Open: atıf, lisans bağlantısı ve değişiklik bildirimi biçimi yeterli mi? Ticari klinik
  yazılımı kullanımı için lisans sahibinden yazılı teyit alınmalı mı ([ADR 0003](adr/0003-flame-verisi-sifrelenmez.md))?
- FLAME'den üretilen sentetik veriyle eğitilmiş kendi modelimizin ağırlıkları FLAME lisansında
  "uyarlanmış materyal" sayılır mı? Sayılırsa bu ağırlıkları şifreli dağıtmak lisansın teknik
  önlem maddesine takılır mı? (ADR 0021'in açık sorusu.)
- Apache-2.0 modelleri şifreli dağıtmak lisans koşullarıyla (kopya, değişiklik bildirimi, NOTICE) uyumlu mu?

### §5–§6 Koruma sınırı, lisans iptali, çevrimdışı kullanım

- "Kesin koruma değildir" ifadesi hukuki olarak ne sonuç doğurur; müşteriye karşı yanıltıcı olmaz mı?
- Lisans iptalinde çevrimdışı yetkinin 30 güne kadar sürmesi sözleşmede nasıl yazılmalı?
- Kullanıcıya önceden bildirim yapmadan yeni model işlemlerinin durması kabul edilebilir mi?

### §7 Kişisel veri (KVKK)

- Klinik veri sorumlusu, NasoFrame yazılım sağlayıcısı olarak veriye erişmiyor; bu roller sözleşmede
  yeterince açık mı? Lisans sunucusundaki klinik verisi için aydınlatma ve sözleşme dayanağı ne olmalı?
- Sağlık verisi özel nitelikli olduğundan kullanıcıya yüklenen yükümlülükler (rıza, aydınlatma,
  güvenlik) ve yazılımın sağladığı teknik tedbirlerin anlatımı doğru mu?

### §8 Sorumluluk ve tıbbi sınıflandırma

- Sorumluluk sınırlaması, kasıt ve ağır kusur sorumluluğunun önceden kaldırılamayacağı kuralları
  (ör. TBK md. 115) ve genel işlem koşullarının denetimi (ör. TBK md. 20–25) açısından geçerli mi?
- Yazılım, cerrahi sonuç simülasyonu ve hastaya rapor işlevleri nedeniyle tıbbi cihaz yazılımı
  sayılır mı (TİTCK / tıbbi cihaz mevzuatı)? Sayılırsa EULA ve pazarlama dili ("planlama aracı")
  yeterli mi?
- Kullanıcılar tacir/hekim mi, tüketici mi; tüketici mevzuatı uygulanır mı?

## 3. Taslakta hiç olmayan maddeler (eklenmesi düşünülmeli)

Uygulanacak hukuk ve yetkili mahkeme/tahkim; fesih ve sonuçları (veri çıkarma süresi dahil);
garanti reddi ve ayıp; destek, güncelleme ve süreklilik yükümlülüğü; ücret ve abonelik
(SAM-20 ile birlikte); deneme sürümü; lisans devri ve alt lisans; ihlal halinde tazmin ve
fikri mülkiyet ihlali iddiaları; elektronik onay (tıkla-kabul) ve kabul kaydının tutulması;
sözleşme dili/sürümleme; ihracat ve yaptırımlar.

## 4. Doldurulacak yer tutucular

`[ŞİRKET ADI]`, `[SÖZLEŞME SÜRÜMÜ]`, `[TARİH]`, `[İLETİŞİM E-POSTASI]`, `[ŞİRKET ADRESİ]`
(EULA başlık bölümü, §2 ve §10). Bu bilgiler yalnız şirketten gelir; mühendislik tarafı tahmin etmez.

## 5. Kapanış ölçütü

Avukat metni onaylar, yer tutucular doldurulur, "TASLAK" satırı kaldırılır, sürüm ve tarih işlenir,
kabul ekranı (arayüz işi) bu sürüme bağlanır. Tamamlanana kadar EULA dağıtım paketine konmaz.
