TASLAK — hukuk incelemesinden geçmeden dağıtılmaz.

# NasoFrame Son Kullanıcı Lisans Sözleşmesi

Sürüm: [SÖZLEŞME SÜRÜMÜ]
Yürürlük tarihi: [TARİH]
Lisans veren: [ŞİRKET ADI]

## 1. Kapsam

Bu taslak, NasoFrame yazılımının ve onunla sunulan korunan model
paketlerinin kullanım koşullarını düzenler.
“Kullanıcı”, yazılımı lisans kapsamında kullanan kişi veya kuruluştur.
Satın alınan paket, süre ve koltuk sayısı ilgili sipariş veya lisans
belgesinde belirtilir; bu taslak bunlara ilişkin değer belirlemez.
Üçüncü taraf bileşenler için 4. bölümdeki istisnalar geçerlidir.
Emredici mevzuatın kullanıcıya tanıdığı haklar saklıdır.

## 2. Lisans verilmesi

[ŞİRKET ADI], geçerli lisans süresi ve koltuk sınırı içinde yazılımı
kurma ve kullanma yönünde sınırlı, münhasır olmayan kullanım hakkı verir.
Yazılımın veya korunan modellerin mülkiyeti kullanıcıya devredilmez.
Kullanıcı, lisans belgesinde tanımlanan kurulum ve kullanım kapsamına uyar.
Lisans anahtarının paylaşılması ek koltuk veya alt lisans hakkı doğurmaz.
Yedekleme ve kurum içi erişim, lisans kapsamı ve hasta verisi
yükümlülükleri gözetilerek yürütülür.

## 3. Korunan modeller

Bu bölüm yalnızca NasoFrame'in kendi geliştirdiği, şifreli dağıtılan ve
manifestinde `encrypted: true` işareti bulunan model paketlerine uygulanır.
Bir dosyanın `.onnx` uzantısı taşıması onun açık model olduğu anlamına gelmez.
Üçüncü taraf bir model yalnız şifreli olması nedeniyle bu kapsama alınamaz.

Emredici mevzuatın izin verdiği haller saklı kalmak üzere, bu korunan
modellerin tersine mühendisliği, şifresinin çözülmesi, bellekten çıkarılması,
yeniden dağıtılması ve türev model eğitimi için kullanılması yasaktır.
Bu yasak, korunan model ağırlıklarının veya bunlardan çıkarılan bilgilerin
başka bir modelin eğitiminde kullanılması için de geçerlidir.
Yetkili uygulamanın olağan çalışması sırasında gerçekleştirdiği çözme ve
belleğe yükleme işlemleri kullanım lisansının kapsamındadır.
Bu bölümdeki kısıtlamalar 4. bölümdeki bileşenlere genişletilemez.

## 4. İstisnalar ve üçüncü taraf lisansları

FLAME 2023 Open (CC-BY-4.0) ve diğer üçüncü taraf bileşenler, kendi
lisanslarının koşullarına tabidir.
Bu lisansların verdiği inceleme, değiştirme ve yeniden dağıtım hakları
bu EULA ile KISITLANMAZ.
Kendi lisanslarının gerektirdiği atıflar, lisans bağlantıları ve değişiklik
bildirimleri korunur; ilgili diğer yükümlülükler yerine getirilir.

FLAME 2023 Open verisi şifrelenmez; şablon, topoloji ve doğrudan
türevleri korunan model şifreleme hattına alınmaz.
Açık geometri yolu korunur ve bu EULA'nın korunan model yasaklarına tabi olmaz.
Bu istisna, başka FLAME sürümleri veya bileşenleri için kullanım izni vermez.

Açık kaynak bileşenler, [lisans kaydında](LISANS_KAYDI.md) belirtilen
kendi lisanslarıyla sunulur.
Ürün içindeki lisans ve atıf bildirimleri dağıtımın parçasıdır.
Bu EULA ile üçüncü taraf lisansı arasında ilgili bileşen bakımından
çelişki bulunursa üçüncü taraf lisansının verdiği haklar korunur.

## 5. Kesin koruma değildir

Model şifreleme ve lisans denetimleri teknik bir caydırıcıdır;
kesin koruma veya çıkarılamazlık garantisi vermez.
Yetkili çalışma sırasında model bellekte veya hesaplama sağlayıcısında açılır.
Yönetici erişimi, değiştirilmiş istemci, bellek/GPU dökümü veya işletim
sistemi takas ve döküm mekanizmaları tümüyle engellenemez.
Teknik önlemlerin sınırları 3. bölümün kapsamını genişletmez.

## 6. Lisans anahtarı ve etkinleştirme

Kullanıcı lisans anahtarını gizli tutar ve yetkisiz kişilerle paylaşmaz.
Etkinleştirme, kurulumu lisansa bağlar ve kullanılabilir koltuğu tahsis eder.
Çevrimdışı kullanım, doğrulanmış lisans ve model anahtarı yetkisinde
tanımlanan sürelerle sınırlıdır; süresiz çevrimdışı kullanım vaat edilmez.
Süre uzatımı için gereken yenileme ve anahtar yetkilendirmesi ayrıca yapılır.
Lisans süresi veya model yetkisi sona erdiğinde yeni model işlemleri durabilir.

Koltuk bırakma işlemi yerel model yetkisini temizler; sunucu tarafındaki
koltuk serbest bırakma için bağlantı ve sunucu onayı gerekebilir.
Ağ hatası, temizlenmiş yerel model yetkisini kendiliğinden geri getirmez.
Çevrimdışı kurulumlar iptali anında öğrenemeyebilir; mevcut yetkinin
son geçerlilik zamanı çevrimdışı kullanımın üst sınırıdır.
Lisans işlemleri hasta deposunun şifreleme anahtarını silmez.

## 7. Hasta verisi sorumluluğu

Hasta verileri yerel ortamda kalır ve şifreli depolamada tutulur.
NasoFrame hasta verisine erişmez; lisans ve güncelleme hizmetlerine
hasta fotoğrafı, taraması veya klinik kayıt gönderilmez.
Kullanıcı, veri toplama ve işleme için gereken hukuki dayanakları,
bilgilendirmeleri ve gerektiğinde izinleri sağlamaktan sorumludur.
Erişim yetkileri, cihaz güvenliği, yedekleme, saklama süreleri ve güvenli
silme süreçleri kullanıcı veya ilgili sağlık kuruluşunca yönetilir.
Kullanıcının dışa aktardığı veya paylaştığı veriler için de bu sorumluluk sürer.

## 8. Sorumluluk sınırı ve tıbbi karar desteği

NasoFrame bir planlama aracıdır; klinik karar ve uygulama kullanıcıya aittir.
Model çıktıları ve görselleştirmeler sonuç garantisi oluşturmaz.
Kullanıcı çıktıları klinik bulgularla karşılaştırır ve uygunluğunu değerlendirir.
Yazılım tek başına tanı, tedavi kararı veya cerrahi sonuç taahhüdü vermez.
Sorumluluğun kapsamı ve olası sınırları, uygulanacak hukuk ve nihai sözleşme
incelemesinde belirlenir; bu taslak parasal sorumluluk tavanı belirlemez.
Emredici hukukla sınırlandırılamayan sorumluluklar ve haklar saklıdır.

## 9. Değişiklikler

Sözleşme değişiklikleri sürüm ve yürürlük tarihiyle kullanıcıya bildirilir.
Bildirim, kabul ve mevcut lisanslara uygulanma koşulları nihai metinde
hukuk incelemesiyle kesinleştirilir; sessiz kabul varsayılmaz.
Değişiklikler üçüncü taraf lisanslarının verdiği hakları daraltamaz.

## 10. İletişim

Lisans, destek ve sözleşme soruları için: [ŞİRKET ADI].
İletişim e-postası: [İLETİŞİM E-POSTASI].
Tebligat adresi: [ŞİRKET ADRESİ].
Bu yer tutucular dağıtım öncesinde doğrulanmış bilgilerle tamamlanmalıdır.
