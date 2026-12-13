# 0017 — Hasta ve seans kayıtları, denetim kaydı, KVKK işlemleri

- Durum: önerildi
- Tarih: 2026-12-13
- Karar verenler: Samet (SAM-16); arayüz için Sadık (SAD-12), rıza metni için hukuk incelemesi gerekiyor

## Bağlam

Ürün planı §8.1: hasta kaydı (minimum veri), seans geçmişi, rıza akışı, tüm
hasta verisini silme. §9: yerel şifreli depolama, imha. SAM-15 kullanıcı ve
rolleri getiriyor; medya (SAM-5, SAM-13) ve işler (SAM-4) henüz bir hastaya
bağlı değil.

## Karar

### Veri (yalnız gereken)

- **Hasta:** kimlik (rastgele), ad soyad, klinik dosya numarası (isteğe bağlı),
  doğum yılı (isteğe bağlı), oluşturma zamanı. Kimlik numarası, iletişim bilgisi
  ve serbest not tutulmaz.
- **Rıza:** hasta başına açık rıza kaydı: metin sürümü, verildiği zaman, kaydeden
  kullanıcı, geri alındığı zaman. Geçerli rıza yoksa o hastaya iş oluşturulamaz.
- **Seans:** hasta, tarih, etiket (isteğe bağlı), medya (`file_id`, tür,
  görünüm), işler (`job_id`).
- Kayıtlar `naso-store` içinde ayrı, şifreli bir veritabanındadır ve yedeğe
  girer.

### Denetim kaydı

- Yalnız ekleme yapılır: sıra, zaman, kullanıcı kimliği (kurulum modunda boş),
  eylem, nesne türü ve kimliği, sonuç. **Hasta adı ya da dosya adı yazılmaz.**
- Her girdi öncekinin özetini taşır; araya girme ve silme fark edilir.
- Giriş, başarısız giriş, hasta oluşturma/görme/silme/dışa verme, iş oluşturma,
  cihaz eşleştirme ve kullanıcı yönetimi yazılır. Hasta silinse de denetim
  girdileri (yalnız kimlikler) kalır. Yalnız admin okur.

### KVKK işlemleri

- **Hasta silme** (admin, hekim): hasta, rıza, seanslar, medya dosyaları, iş
  kayıtları ve sonuçları silinir. Hasta kayıtlarıyla aynı işlemde şifreli bir
  temizlik kaydı açılır. Kuyruk çalışan işleri iptal edip sonuçları siler.
  Sonra medya ve telefon yükleme kayıtları temizlenir. Başka bir hastanın
  seansında kullanılan dosya korunur. Yarıda kalan temizlik aynı silme isteğiyle
  veya masaüstü yeniden açıldığında sürer. Eski yedeklerdeki kopyaları klinik
  yönetir. Arayüz bunu kullanıcıya bildirir.
- **Dışa verme** (admin, hekim): hastanın kayıtları (JSON), medya ve GLB
  sonuçları akışla tek TAR arşivinde verilir. Arşivde `records.json`,
  `media/{file_id}` ve `results/{job_id}.glb` bulunur. Denetim girdisi yanıt
  açılmadan yazılır.
- Tüm veriyi imha SAM-5'teki akıştır; bağlantı, kullanıcı ve hasta depolarını da
  kapsamalıdır.

### API (loopback)

`/v1/patients` (liste, oluştur), `/v1/patients/{id}` (getir, güncelle, sil),
`/v1/patients/{id}/consent`, `/v1/patients/{id}/sessions`,
`/v1/sessions/{id}` (getir), `/v1/sessions/{id}/media` (medya ekle),
`/v1/sessions/{id}/jobs` (iş oluştur), `/v1/patients/{id}/export`,
`/v1/audit` (admin). Roller: asistan hasta ve seans oluşturur ve görür; silme ve
dışa verme hekim ve adminde. Tipler `contracts` içinde `schema_version`'lıdır.

Masaüstünde kabuk belirteci ve kullanıcı oturumu gerekir. Yeni seans işi medya
listesini seans kaydından alır. Rıza denetimi, rıza değişiklikleri ve iş kabulü
birbirine göre sıralanır. İş kimliği önce seansa yazılır. İşi kabul etmeden
süreç kesilirse açılışta kuyrukta karşılığı bulunmayan bağlantı kaldırılır.

## Sonuçlar

- `POST /v1/jobs` olduğu gibi kalır (geliştirme ve arayüz uyumu); hekim akışı
  işleri seans üzerinden açar. Kullanıcılar etkinleşince seanssız iş oluşturmanın
  kapatılıp kapatılmayacağı SAD-12 ile kararlaştırılır.
- Rıza metni hukuk incelemesi bekliyor; sürüm numarası kayıtta tutulur.
- Yedek biçimine yeni depoların eklenmesi yedek sürümünü artırır.

## Değerlendirilen alternatifler

- Hasta bilgisini iş isteğine (`JobRequest`) gömmek: sözleşme değişir ve kimlik
  bilgisi işleme hattına taşınır.
- Denetim kaydını düz günlük dosyasına yazmak: kurcalanması fark edilmez.
