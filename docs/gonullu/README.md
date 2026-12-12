# GOR-2 gönüllü veri pilotu

Hedef 10–15 yetişkin gönüllüden ilk rızalı veriyi almak ve uygun kayıtları kişi bazında ayrılmış referans sete kazandırmaktır. [Ürün planı §5.6, §6.3, §7, §10 ve GOR-2](../URUN_PLANI.md)

| Teslim | Durum |
|---|---|
| [Aydınlatma metni](aydinlatma-metni.md) ve [açık rıza formu](acik-riza-formu.md) | Ayrı **Taslak v1** metinleri. Genel yaygınlaştırma için resmî veri sorumlusu ve hukuk incelemesi bekliyor. |
| [Çevrimdışı örnek envanteri](../../ml/volunteers/README.md) | Sentetik provada sınanabilir. |
| [Tarama cihazı veya hizmeti](tarama-hizmeti.md) | Pilot için yerinde hizmet önerisi ve cihaz kabul protokolü hazır. Tedarik ve fiziksel prova bekliyor. |
| İlk 10–15 gönüllü ve rızalı ilk veri | İlk pilot turunda çevrimdışı imzalı pilot rızalarıyla 5 gönüllüden 34 telefon fotoğrafı alındı (10 Ara 2026); kalite ve açı ön incelemesi yapıldı. 10–15 hedefinin altında; kalan 5–10 kişi, video ve referans tarama sonraki çekim turunda eklenecek. |

## Saha açılışı

1. Görkem, operasyon ve veri sorumlusu temsilcisini belirler. Veri sorumlusu ve hukuk danışmanı amaçları, metinlerin boş alanlarını, süreleri, imha sürecini, aktarım durumunu, özel nitelikli veri tedbirlerini ve VERBİS yükümlülüğünü doğrular. Gereken kayıt ve sözleşmeleri veri toplamadan önce tamamlar. Pilot yerel işleme esasına göre hazırlanmıştır. [KVKK biyometrik veri rehberi](https://kvkk.gov.tr/SharedFolderServer/CMSFiles/bd06f5f4-e8cc-487e-abe1-d32dc18e2d7e.pdf) · [VERBİS uygulama duyurusu](https://www.kvkk.gov.tr/Icerik/8577/kisisel-verileri-koruma-kurulunun-04-09-2025-tarihli-ve-2025-1572-sayili-kararinin-uygulama-esaslarina-iliskin-kamuoyu-duyurusu)
2. Şifreli dosya deposunu, ayrı rıza arşivini ve şifreli yedeği yetkili hesaplarla açar. Geri yükleme provasında güncel geri çekme kayıtları uygulanmadan eski veriler kullanıma açılmaz. Envanter, kimlik eşlemesi ve imzalı belgeler ayrı erişim yetkileriyle tutulur.
3. Tarama hizmeti veya cihazı seçilir. [Cansız fantom kabul provası](tarama-hizmeti.md) tamamlanır. Onaylı telefon, tarayıcı, yazılım ve kalibrasyon bilgileri birer rastgele kaynak koduyla cihaz kaydına yazılır.

## İlk gönüllülerin çekimi

1. Yetişkin gönüllülere katılımın isteğe bağlı olduğunu ve istedikleri anda durabileceklerini açıklayın. Klinik hasta arşivinden ve önceki projelerden veri almayın. Davet, farklı yaş grupları, ten tonları ve sakal/gözlük gibi çekimi etkileyen görünümler için çeşitliliği gözetir. Demografik özellikleri envantere yazmadan katılımı planlayın.
2. Çekimden önce aydınlatma metnini verin ve soruları yanıtlayın. Açık rızayı ayrı formda, seçilen amaçlar için alın. Gönüllüye başvuru kanalını ve rıza belge kodunu verin. Arşivde rıza kodunu ve imzalı sürümü bağlayın. Temas bilgisi gerekiyorsa ayrı, yetkili rıza arşivinde tutun.
3. Her gönüllüye rastgele bir katılımcı kodu verin. Atamayı çekimden önce kişi bazında yapın. Pilotun referans katılımcılarını `reference` grubuna, varsa ayrı eğitim katılımcılarını `training` grubuna, doğrulama katılımcılarını `validation` grubuna atayın. Aynı kişi ve tüm seansları aynı grupta kalır. İki amaca birden izin verilmesi referans verisini eğitime açmaz.
4. Aynı seans kodu altında, kurum telefonunun arka kamerasıyla ön, sağ/sol oblik, sağ/sol profil ve bazal fotoğrafları, 5–10 saniye videoyu ve yapılandırılmış ışıkla referans taramayı alın. Sesi kaydetmeyin. Yüz ifadesi ve çekim koşullarını mümkün olduğunca sabit tutun. Gönüllü durmak isterse çekimi durdurun.
5. Şifreli depoda paketleri açıp fotoğraf kapsamını, video yönünü ve görüntü kalitesini, mesh ölçeğini ve burun kapsamasını doğrulayın. Dosyaları seans koduyla eşleyin. Kimlik içeren adları, GPS ve benzeri gereksiz üstveriyi ayıklayın. Değerlendirme için gerekli kamera ve yön bilgilerini saklayın. Her paketin varlık koduna bir dosya listesi ve SHA-256 özetleri bağlayın. `record-session` komutuna yalnız kalite kontrolünden geçen paketleri girin. Kısmi seansı ayrı kaydedin. Referans setine tam seans alın.

İlk rızalı veri tesliminde yetkili sorumlu, envanterdeki `pilot` kaydını imzalı rıza arşivi ve doğrulanmış medya paketleriyle karşılaştırır. En az bir kabul edilmiş paketi olan farklı gönüllü sayısını ve aynı seansta üç paketi de tamamlanan referans gönüllü sayısını kaydeder. 10–15 kişilik ilk katılım hedefini ve eksik seansların nedenlerini kimliksiz toplamlarla raporlar. Cihaz provası ve sentetik kayıtlar bu sayılara girmez.

## Rıza geri çekme ve saklama süresi

1. Yetkili sorumlu başvuruyu ayrı arşivde doğrular. Rıza belge koduyla, gönüllünün seçtiği kapsam için `revoke` işlemini hemen uygular. Saklama süresi dolan izinler de `eligible` çıktısından otomatik düşer.
2. Etkilenen varlıkları ve türevlerini şifreli deponun seans listesinde belirler. Kullanımı durdurur. Kuyruktaki işler, dışa aktarılmış listeler, ara dosyalar, veri seti sürümleri ve yedekler için erişim ve imha işlemlerini onaylı politikaya göre yürütür. Eğitim ve değerlendirme işleri, veri yüklemeden hemen önce güncel `eligible` listesini alır. Daha önce üretilmiş model veya raporlar için veri sorumlusu başvuruyu ayrıca değerlendirir.
3. İmha ve gerekli ispat kayıtlarını kısıtlı arşive kaydeder. Envanter geri çekilen izne dayalı yeni seans ve veri seçimini engeller. Dosya ve yedek imhasını yetkili ekip uygular. [KVKK silme, yok etme veya anonim hâle getirme yönetmeliği](https://www.kvkk.gov.tr/Icerik/5441/KISISEL-VERILERIN-SILINMESI-YOK-EDILMESI-VEYA-ANONIM-HALE-GETIRILMESI-HAKKINDA-YONETMELIK)
