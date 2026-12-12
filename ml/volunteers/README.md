# GOR-2 gönüllü örnek envanteri

Python 3.10+ standart kütüphanesiyle çevrimdışı çalışır. Her örnek paketi rıza belge kodu, rastgele katılımcı ve seans kodu, çekim tarihi, kaynak cihaz kodu, varlık kodu ve kullanım amacıyla ilişkilendirilir. [Saha akışı ve belge taslakları](../../docs/gonullu/README.md)

SQLite dosyasını Git dışında, erişimi kısıtlı şifreli birimde tutun. Şifreleme dosya sisteminde veya depolama katmanında sağlanır. İmzalı formu ve varsa kimlik eşlemesini ayrı arşivde saklayın. Medya dosyaları şifreli depoda durur. Rastgele UUIDv4 kodları, ayrı arşiv ve depodaki rıza belgesi, kaynak cihaz ve medya manifestine bağlanır. Envanter yalnız kod, tarih, belge sürümü ve izin durumunu tutar.

## Sentetik prova

Repo kökünden PowerShell ile çalıştırın. Aşağıdaki komutlar geçici bir dizinde, yalnız yapay referanslardan oluşan bir kayıt oluşturur.

```powershell
$pilotDir = Join-Path ([IO.Path]::GetTempPath()) ('naso-gor2-' + [guid]::NewGuid())
New-Item -ItemType Directory -Path $pilotDir | Out-Null
$db = Join-Path $pilotDir 'synthetic.sqlite3'
$today = Get-Date -Format 'yyyy-MM-dd'
$end = (Get-Date).AddDays(1).ToString('yyyy-MM-dd')
$participant, $consent, $session, $photos, $video, $scan, $phone, $scanner = 1..8 | ForEach-Object { [guid]::NewGuid().ToString() }

python -m ml.volunteers.inventory --db $db init --mode synthetic
python -m ml.volunteers.inventory --db $db add-consent --participant $participant --consent $consent --split reference --form-version 1 --signed-on $today --valid-through $end --evaluation
python -m ml.volunteers.inventory --db $db record-session --consent $consent --session $session --captured-on $today --photos $photos --video $video --scan $scan --phone-source $phone --scan-source $scanner
python -m ml.volunteers.inventory --db $db cohort
python -m ml.volunteers.inventory --db $db revoke --consent $consent
python -m ml.volunteers.inventory --db $db cohort
```

İlk `cohort` çıktısında bir tam referans katılımcısı ve bir seans görünür. Geri çekme sonrasında her iki sayaç sıfır olur. Bütün çıktılar `synthetic` modunu gösterir.

## Pilot kayıtları

- Gerçek pilot için saha açılışı tamamlandığında ayrı bir `init --mode pilot` veritabanı oluşturun. Mod her çıktıda yer alır ve oluşturulduktan sonra CLI ile değiştirilemez. `pilot` modu envanterin türünü belirtir. İmza, cihaz provası ve gerçek dosyalar yetkili ekip tarafından doğrulanır.
- İmzalı formun sürümünü, imza tarihini ve onaylı son kullanım gününü `add-consent` ile girin. Son gün dahildir. Komut yerel tarihi kullanır. Pilot iş istasyonunun saat dilimi `Europe/Istanbul` olmalıdır. İşaretli amaçları `--evaluation` ve/veya `--training` ile kaydedin. Değerlendirme izni `reference` ve `validation`, eğitim izni `training` grubu için geçerlidir. Katılımcı ve grubu bir kez kaydedilir.
- `record-session` aynı çekime ait onaylanmış fotoğraf seti, video ve tarama paketlerini indeksler. En az bir paket gerekir. Fotoğraf ve video için `--phone-source`, tarama için `--scan-source` girilir. Varlık kodları ayrı depodaki dosya listesine ve kalite kontrol kaydına bağlanır. Tekrar çekimi yeni seans olarak kaydedin. Aynı seansın üç paketi tamamlandığında kayıt referans çıktısına alınır.
- `eligible --split reference|validation|training` ile veri yüklemeden hemen önce güncel uygun örneklerin JSON listesini alın. Çıktı da takma adlı kişisel veri içerir ve yetkili şifreli ortamda kalır. `cohort` yalnız sayıları verir. `participants_with_eligible_data`, aktif izin altında en az bir paket kaydı olan farklı katılımcıları sayar. `complete_reference_participants` ve `complete_reference_sessions` aynı seansta üç paketi olan referans kayıtlarını sayar. Saha kabulünde sayıları imzalı belgeler ve kalite kayıtlarıyla doğrulayın.
- `revoke --consent KOD --purpose evaluation|training|all` seçilen izne dayalı yeni kayıt ve kullanımı kapatır. İzin süresi dolduğunda kayıt `eligible` ve `cohort` kapsamından çıkar. Dosyaların, yedeklerin ve türevlerin imhasını veri sorumlusu saha prosedürüne göre yürütür.

Testleri repo kökünden çalıştırın.

```powershell
python -m unittest discover -s ml/volunteers/tests -v
```
