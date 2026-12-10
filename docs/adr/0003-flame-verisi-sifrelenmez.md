# 0003 — FLAME 2023 Open verisi model paketi şifrelemesine sokulmaz

- Durum: önerildi (hukuki teyit bekleniyor)
- Tarih: 2026-12-10
- Karar verenler: Serhat (ORT-3)

## Bağlam

Plan §9 ve SAM-18 model paketlerini şifreliyor. FLAME 2023 Open "Open Model License" (CC-BY-4.0 tabanlı) şunu içeriyor: "You may not apply legal terms or technological measures that legally restrict others from doing anything the license permits."

## Karar

- FLAME 2023 Open model verisi ve doğrudan türevleri (şablon, topoloji) SAM-18 şifrelemesine sokulmaz; EULA'daki tersine mühendislik yasağı bu verileri kapsamaz.
- Şifreleme yalnız kendi eğittiğimiz modellere (M1–M6) uygulanır.
- Ürün içi "Lisanslar / Atıflar" sayfasında FLAME atfı, lisans linki ve değişiklik notu yer alır.
- Standart FLAME (2017/2019/2020/2023) ve FLAME doku modeli (CC-BY-NC-SA) kullanılmaz.
- ps-license@tue.mpg.de adresinden ticari klinik yazılımı senaryosu için yazılı teyit alınır; sonuç bu ADR'ye eklenir.

## Sonuçlar

- Lisans ihlali riski azalır; kendi modellerimizin koruması etkilenmez.
- SAM-18 uygulaması FLAME dosyalarını paket dışı tutmalıdır (Samet'e bildirilecek).

## Değerlendirilen alternatifler

- Tüm model paketlerini şifrelemek: lisansın teknik önlem maddesiyle çelişme riski nedeniyle reddedildi.
