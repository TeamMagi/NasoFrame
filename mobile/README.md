# mobile

NasoFrame çekim uygulaması: React Native + VisionCamera (iOS + Android). Sahibi: Sadık (SAD-7, SAD-16, SAD-17).

- Yalnız klinik personeli kullanır; hasta erişimi yoktur.
- Yalnız eşleştirildiği klinik bilgisayarıyla, klinik Wi-Fi'ı üzerinden konuşur; ona ulaşamazsa çalışmaz.
- Rehberli foto/video çekimi ve galeriden yükleme. Çekilen dosyalar galeriye kaydedilmez, teslimden sonra silinir.

Ayrıntı: [docs/URUN_PLANI.md §5.1.1](../docs/URUN_PLANI.md).

## Geliştirme

Gereksinimler: Node ≥ 22.13 (Metro için), JDK 17 ve Android SDK.

```sh
npm ci
npm test
npx tsc --noEmit
cd android && ./gradlew assembleDebug
```

Bu repoda iOS yerel modülü henüz yok; macOS'ta yazılacak.

Yapı: `src/core` protokol ve kuyruk, `src/native` Android modülü arayüzü, `src/screens` ekranlar.

Güvenlik: çekimler galeriye kaydedilmez; sunucu sertifikası SPKI ile sabitlenir; belirteç Keychain'de tutulur; ekran görüntülerini engellemek için `FLAG_SECURE` kullanılır.

### Windows notu

Kullanıcı yolu ASCII dışı karakter içeriyorsa Android C++ derlemesi düşebilir. Projeyi ASCII bir klasöre aynalayıp `GRADLE_USER_HOME`'u da ASCII bir yola alın:

```bat
robocopy "%USERPROFILE%\Desktop\NasoFrame" C:\nf-build\NasoFrame /MIR
set GRADLE_USER_HOME=C:\nf-build\gradle
cd /d C:\nf-build\NasoFrame\mobile\android
gradlew assembleDebug
```

Ayrıntı ADR 0023.
