# 0011 — Şifreli dosya deposu, imha ve yedekleme (SAM-5)

- Durum: önerildi
- Tarih: 2026-12-12
- Karar verenler: Samet (SAM-5)

## Bağlam

Ürün planı (§9) SQLite yanında şifreli bir dosya deposu, "imha = anahtar silme + dosya silme" ve kliniğin harici diskine/NAS'ına zamanlanmış şifreli yedek ister. Kabul ölçütü yedekten geri yükleme testidir. İş deposu ve ana anahtar [ADR 0007](0007-kalici-is-deposu.md) ile kuruldu.

## Karar

1. **Düzen.** Aynı veri dizininde iş deposu (`jobs.sqlite3`), dosya indeksi (`files.sqlite3`), şifreli dosyalar (`blobs/<kimlik>`) ve kurtarma zarfı (`recovery.bin`) durur. İki depo ayrı süreç kilidi alır. Ana anahtar dizin başına tektir ve işletim sistemi anahtar deposundadır; ilk üretimi `key.lock` kilidiyle yapılır.
2. **Dosya şifreleme.** Her dosyanın rastgele 32 baytlık kendi anahtarı vardır ve ana anahtarla (dosya kimliğine bağlı) sarılıp indekste tutulur. İçerik 64 KiB parçalar hâlinde XChaCha20-Poly1305 ile şifrelenir; nonce parça sayacı ve son-parça bayrağıdır. Kesme, sıra değiştirme ve dosyalar arası ekleme reddedilir. Videolar belleğe alınmadan akışla yazılır ve okunur. Dosya kimliği 128 bit rastgeledir; başka biçimdeki kimlik dosya sistemine hiç ulaşmaz.
3. **SQLite.** İki veritabanı da WAL, `synchronous=FULL`, `secure_delete=ON` ile açılır; WAL yedek alınırken yazmanın sürmesini sağlar.
4. **İmha.** Dosyada önce satır (sarılı anahtar), sonra blob silinir; terminal iş kaydı GLB'siyle silinir; ardından WAL boşaltılır. Bütün depoda önce anahtar deposundaki ana anahtar, sonra deponun kendi dosyaları silinir; tanınmayan dosyalara dokunulmaz.
5. **Kurtarma anahtarı.** Yedek başka bilgisayarda açılabilmeli, ana anahtar ise yalnız eski bilgisayardadır. Kurulumda 256 bitlik rastgele bir kurtarma anahtarı üretilir, kliniğe bir kez gösterilir; `recovery.bin` ana anahtarın bu anahtarla sarılmış hâlidir. Böylece zamanlanmış yedek gözetimsiz alınır, kurtarma anahtarı yalnız geri yüklemede istenir.
6. **Yedek.** SQLite anlık görüntüleri `VACUUM INTO` ile önce iş deposundan, sonra dosya indeksinden alınır; böylece iş kayıtlarının başvurduğu dosyalar yedekte bulunur. Anlık görüntüdeki dosyalar kopyalanır, diskte bulunamayanlar raporlanır, `recovery.bin` eklenir ve boyut/SHA-256 listesi ana anahtarla mühürlenir. Yedek önce `.partial` dizinde kurulur. Her yedek tamdır.
7. **Geri yükleme.** Yalnız boş hedefe yapılır. Zarf, manifest ve her dosya doğrulanır; hata olursa yarım hedef bırakılmaz. Hedef dizin için farklı bir anahtar kaydı varsa üzerine yazılmaz.

## Sonuçlar

- Kurtarma anahtarı kaybolursa yedekler açılamaz; kurulum ekranı bunu açıkça söylemeli (SAD-12).
- İmhadan önce alınmış yedekler kurtarma anahtarıyla hâlâ açılabilir. Yedeklerin imhası ve saklama süresi kliniğin sorumluluğundadır (sözleşme, KVKK kılavuzu).
- Süreç yedek ya da geri yükleme sırasında kesilirse yedek hedefinde `*.partial`, geri yükleme hedefinin yanında `.nasoframe-restore-*.partial` dizini kalabilir. İçerikleri şifrelidir, ama veri dizininin dışında oldukları için imha bunları silmez.
- Geri yükleme, veri taşındıktan sonra ama anahtar kurulmadan kesilirse hedefte anahtarsız bir dizin kalır ve yeni deneme "hedef boş değil" hatası verir. Yedek sağlam kalır; dizin silinip yeniden yüklenir. Arayüz bunu açıklamalı (SAD-12).
- SSD'de silinen blokların fiziksel silinmesi garanti edilemez; koruma anahtarın silinmesine dayanır.
- Artımlı yedek yok; video arttıkça yedek süresi ve boyutu büyür.
- Zamanlama, saklama sayısı ve arayüz bu görevde yok. `naso-api-dev` henüz dosya deposunu kullanmıyor; yükleme ucu SAM-9/SAM-13 ile gelir.

## Değerlendirilen alternatifler

- Parola (Argon2id) ile yedek: zayıf parola riski ve yeni bağımlılık; SAM-15'te parola altyapısı gelince ikinci zarf türü olarak eklenebilir.
- Yalnız anahtar deposuna güvenmek: disk ya da bilgisayar kaybında yedek açılamazdı.
- SQLite dosyalarını kopyalamak: açık depoda tutarsız kopya üretebilirdi.
- Dosyaları ana anahtarla doğrudan şifrelemek: tek dosyanın anahtarını yok etmek mümkün olmazdı.
