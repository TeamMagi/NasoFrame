# Çok koltuklu klinik: iki bilgisayarla elle kabul (SAM-19)

Durum: **sürüm kapısı kılavuzu**. Arka plan: [ADR 0022](../adr/0022-cok-koltuklu-klinik.md).
Otomatik test (`crates/seat/tests/two_machines.rs`) protokolü, yetkileri ve iptali
gerçek TCP/TLS üzerinden sınar; **güvenlik duvarını, mDNS'i, gerçek ağ kartını,
WebView'i, işletim sistemi anahtar deposunu ve koltuk diskini sınamaz**. Bu kılavuz
o boşluğu kapatır. Gerçek hasta verisi kullanılmaz: yalnız sentetik hasta ve sentetik
fotoğraf (ör. "Deneme Hasta").

## 1. Ön koşullar

| Gereken | Ayrıntı |
|---|---|
| İki bilgisayar | Aynı klinik ağında, tercihen **kablolu** (Wi-Fi istemci yalıtımı varsa koltuk bağlanamaz) |
| Ana bilgisayar | NasoFrame kurulu, lisans etkin ve **`seats` ≥ 2**; yönetici hesabı kurulmuş |
| Koltuk | Aynı NasoFrame sürümü, **temiz kurulum** (bu bilgisayarda ana bilgisayar verisi yok) |
| Ağ | Ana bilgisayarda 47821/TCP gelen bağlantı, **özel ağ profilinde** açık; macOS koltukta "yerel ağ" izni verilebilir |
| Araçlar | Wireshark (isteğe bağlı), dosya arama aracı (koltuk diski denetimi) |

Test kaydı: tarih, sürüm numaraları, işletim sistemleri, ağ türü ve sonuçlar §4 tablosuna
yazılır.

## 2. Hazırlık

1. **Koltuğu koltuk kipine alın.** Koltuk bilgisayarında uygulamayı bir kez
   `NasoFrame --seat` ile başlatın. Bilgisayarda ana bilgisayar verisi varsa uygulama
   bunu reddeder ("Bu bilgisayarda ana bilgisayar verisi var; koltuk kipine geçilemez.")
   — bu **beklenen** korumadır; temiz bir bilgisayar kullanın. Kip işareti (`mode.json`)
   kalıcıdır; sonraki başlatmalarda bayrak gerekmez. Geri dönmek için `NasoFrame --host`
   (koltuk eşleştirme kaydı diskte kalır; kaldırmak için önce pencerede "Eşleşmeyi
   kaldır" kullanın).
2. Koltukta açılan pencere **"Koltuk eşleştirme"** sayfasıdır. Durum:
   "Bu bilgisayar henüz bir ana bilgisayara bağlı değil."
3. Ana bilgisayarda NasoFrame'i açın ve yönetici ile oturum açın.

## 3. Adımlar

Her adımın "beklenen" sonucu tutmuyorsa kaydedin ve durun; sürüm kapısı geçmez.

### 3.1 Eşleştirme ve onay

> **Not:** "Koltuk ekle" ekranı arayüz ekibinin işidir (SAD-12). O zamana kadar
> eşleştirme, **hata ayıklama derlemesinde** (`cargo tauri dev`) ana pencerenin
> DevTools konsolundan başlatılır. Parola konsola yazılmaz, istemle sorulur.

Ana bilgisayarın DevTools konsolunda:

```js
const api = window.__NASOFRAME_API__;
const baslik = { Authorization: `Bearer ${api.token}`, 'Content-Type': 'application/json' };
const cagri = async (yontem, yol, govde, oturum) => {
  const yanit = await fetch(api.baseUrl + yol, {
    method: yontem,
    headers: oturum ? { ...baslik, 'X-NasoFrame-Session': oturum } : baslik,
    body: govde === undefined ? undefined : JSON.stringify(govde),
  });
  return { durum: yanit.status, govde: yanit.status === 204 ? null : await yanit.json() };
};
const giris = await cagri('POST', '/v1/auth/login',
  { username: prompt('Kullanıcı adı'), password: prompt('Parola') });
const oturum = giris.govde.session;
const teklif = await cagri('POST', '/v1/link/pairings', { kind: 'seat' }, oturum);
console.log(teklif.govde.uri, new Date(teklif.govde.expires_at * 1000));
```

| # | Adım | Beklenen |
|---|---|---|
| 1 | Konsoldaki `uri` değerini (başı `nasoframe://pair?d=`) koltuğa aktarın ve koltuktaki sayfada "Eşleştirme bağlantısı" alanına yapıştırın, cihaz adını girin, **Eşleştir**'e basın | Kod 5 dakika geçerlidir. Sayfa: "Yönetici onayı bekleniyor." |
| 2 | Koltuk onaylanmadan koltuğun başka bir şey açamadığını doğrulayın | Ana pencere **açılmaz**; yalnız eşleştirme sayfası görünür |
| 3 | Ana bilgisayarda konsolda `(await cagri('GET', '/v1/link/devices', undefined, oturum)).govde` ile koltuğu bulun (`kind: "seat"`, `state: "pending"`) ve onaylayın: `await cagri('POST', '/v1/link/devices/<id>/approve', undefined, oturum)` | 200. Koltuk birkaç saniye içinde "Ana bilgisayara bağlı." der ve **ana pencere açılır**, eşleştirme sayfası gizlenir |
| 4 | Aynı bağlantıyı ikinci kez kullanmayı deneyin (başka bir temiz koltukta ya da formu yeniden doldurarak) | Reddedilir (kod tek kullanımlıktır) |

### 3.2 Klinik akış (koltuktan)

| # | Adım | Beklenen |
|---|---|---|
| 5 | Koltukta ana pencerede yönetici ya da hekim olarak oturum açın | Başarılı. Oturum yalnız bu koltuğa bağlıdır |
| 6 | Sentetik hasta oluşturun, rıza ekleyin, seans açın, sentetik fotoğrafları yükleyin, işi başlatın | İlerleme akışı koltukta canlı görünür; iş tamamlanır |
| 7 | Sonuç GLB'yi koltukta önizleyin | Model görünür |
| 8 | Ana bilgisayarda aynı hastayı açın | Kayıt orada görünür (tek kopya ana bilgisayardadır) |
| 9 | Koltukta **kullanıcı yönetimi, hasta imha, arşiv dışa aktarma, cihaz yönetimi, lisans etkinleştirme** ekranları/uçları bulunmaz ya da çalışmaz | Bu işlemler yalnız ana bilgisayarda yapılır (ADR 0022 §5) |

### 3.3 Ağ ve dayanıklılık

| # | Adım | Beklenen |
|---|---|---|
| 10 | Ana bilgisayarda uygulamayı kapatın | Koltuk birkaç saniye içinde "Ana bilgisayara ulaşılamıyor; yeniden deneniyor." gösterir; pencere kapanmaz |
| 11 | Ana bilgisayarı yeniden başlatın | Koltuk **yeniden eşleştirme istemeden** bağlanır |
| 12 | Ana bilgisayarın IP'sini değiştirin (DHCP kirası yenileme ya da elle) | Koltuk mDNS ile ana bilgisayarı bulur ve bağlanır (kayıtlı adres güncellenir). mDNS engelliyse bu adım "geçmedi" yazılır ve ağ yöneticisine not düşülür |
| 13 | Ana bilgisayardaki güvenlik duvarı kuralını geçici kapatın | Koltuk "ulaşılamıyor" der; kural açılınca bağlanır |
| 14 | Aynı ağdaki **eşleşmemiş** üçüncü bir bilgisayardan `https://<ana bilgisayar>:47821/v1/health` adresini açın | Yanıt vermez ya da yetkisiz döner; hasta verisi **hiçbir** biçimde görünmez |

### 3.4 İptal ve kimlik

| # | Adım | Beklenen |
|---|---|---|
| 15 | Koltukta uzun süren bir işin ilerleme akışı açıkken, ana bilgisayarda koltuğu kaldırın (`DELETE /v1/link/devices/<id>`, konsoldan `cagri('DELETE', …)`). **Önkoşul:** ana bilgisayarda kaldırılacak koltuktan başka en az bir cihaz (ikinci koltuk ya da telefon) eşleşmiş olmalı ya da iptalden önce yeni bir eşleştirme açık olmalıdır; son cihaz kalkınca dinleyici kapanır (bkz. bölüm 5) | Akış **en geç 5 saniyede** kesilir; koltuk "Bu koltuğun yetkisi kaldırıldı; yeniden eşleştirin." gösterir ve ana pencere gizlenir. Önkoşul sağlanmazsa koltuk bunun yerine "Ana bilgisayara ulaşılamıyor" gösterir; bu da hata sayılmaz ama iptal mesajı görülmez |
| 16 | İptal edilen koltukta yeniden eşleştirin (yeni kodla) | Çalışır; yeni cihaz kaydı oluşur |
| 17 | Ana bilgisayarın bağlantı kimliğini yenileyin (yedekten geri yükleme ya da bağlantı deposunun sıfırlanması bunu yapar) ve koltuğu bağlanmayı deneyecek şekilde bekletin | Koltuk **"Ana bilgisayarın kimliği değişti; güvenlik için bağlantı kesildi"** der, hiçbir istek göndermez. Yeniden eşleştirme çalışır |
| 18 | Lisansı `seats = 2` ile (ana bilgisayar + 1 koltuk) çalışırken ikinci bir koltuk eşleştirip onaylamayı deneyin | Onay **reddedilir** (koltuk sınırı); ilk koltuk etkilenmez |

### 3.5 Disk ve ağ gizliliği

| # | Adım | Beklenen |
|---|---|---|
| 19 | Koltukta uygulama veri dizinini listeleyin (`%LOCALAPPDATA%\<uygulama>\` ya da macOS `~/Library/Application Support/<uygulama>/`) | Yalnız `seat.bin`, `seat.lock`, `mode.json` ve WebView profili vardır; `jobs`, `clinic`, `files`, `users`, `link` depo dosyaları **yoktur** |
| 20 | Koltukta WebView profili klasöründe (ör. `EBWebView`) sentetik hasta adını (ör. "Deneme Hasta") arayın | **Bulunmamalı.** Bulunursa önbellek yazımı açıktır: bulguyu ADR 0022'ye işleyin ve engelleyin |
| 21 | Koltuk ile ana bilgisayar arasındaki trafiği Wireshark ile yakalayın | Yalnız TLS 1.3; düz metin hasta adı, belirteç ya da fotoğraf **yok** |
| 22 | Koltuğun dosya sisteminde cihaz belirtecini düz metin arayın | Bulunmaz (`seat.bin` şifrelidir; anahtar işletim sistemi anahtar deposunda) |

## 4. Sonuç kaydı

| Alan | Değer |
|---|---|
| Tarih / yapan | |
| Ana bilgisayar: işletim sistemi, NasoFrame sürümü | |
| Koltuk: işletim sistemi, NasoFrame sürümü | |
| Ağ: kablolu/Wi-Fi, güvenlik duvarı, mDNS | |
| Geçen adımlar | |
| Geçmeyen adımlar ve not | |
| Sonuç (geçti / kaldı) | |

## 5. Bilinen sınırlar

- Ana bilgisayar kapalıyken koltuk çalışmaz (çoğaltma yoktur).
- Son eşleşmiş cihaz iptal edilince ana bilgisayar dinleyiciyi kapatır (telefon bağlantısının
  mevcut kuralı: dinleyici yalnız eşleştirme açıkken ya da cihaz varken çalışır). Tek koltuk
  bu durumda "iptal edildi" yerine "ulaşılamıyor" görür ve yeni bir eşleştirme dinleyiciyi
  yeniden açana kadar böyle kalır; erişimi yine de yoktur (bağlantı reddedilir).
- İki koltuk aynı hastayı aynı anda düzenlerse son yazan kazanır (sürüm denetimi açık iştir).
- Klinik Wi-Fi'ı istemci yalıtımı yapıyorsa koltuk bağlanamaz; kablolu ağ kullanın.
- Koltuk bilgisayarının fiziksel güvenliği (ekran kilidi, disk şifreleme) kliniğin
  sorumluluğudur; EULA ve KVKK kılavuzunda yer almalıdır.
- Koltuk eşleştirme ekranı ve koltuktan yükleme ekranı arayüz ekibinin işidir (SAD-12);
  protokol hazırdır.
