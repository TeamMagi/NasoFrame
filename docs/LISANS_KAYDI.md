# Lisans kaydı

Kurallar: [URUN_PLANI.md §4.1](URUN_PLANI.md#41-kurallar). Bu tabloya girmeyen hiçbir dış bileşen repoya eklenmez.
Belirsiz durum = ret. Lisans metinlerinin indirme tarihli kopyaları `lisanslar/` altına konur.

| Bileşen | Sürüm / commit | Kaynak URL | Kod lisansı | Ağırlık lisansı | Eğitim verisi ve lisansı | Ticari kullanım | Atıf yükümlülüğü | Kontrol eden | Tarih |
|---|---|---|---|---|---|---|---|---|---|
| FLAME 2023 Open (`FLAME2023Open.zip`, `flame2023_Open.pkl`) | indirilecek (paket içeriği doğrulanacak) | https://flame.is.tue.mpg.de/modellicense.html | — | Open Model License (CC-BY-4.0 tabanlı) + ek koşullar: pornografik ve sahte/yanıltıcı/karalayıcı içerik yasak, sonuç raporlarken FLAME makalesine atıf | — (veri setleri kullanılmıyor; D3DFACS NC → **ret**) | **Evet** (lisans metni: "including commercial use"). Model dosyası ürün şifrelemesiyle kilitlenmez (bkz. not) | Evet: kaynak + lisans linki + değişiklik notu, ürün içi "Lisanslar / Atıflar" sayfası | Serhat (site okundu) | 2026-12-10 |
| thiserror (Rust crate) | 2.x | https://crates.io/crates/thiserror | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Serhat | 2026-12-10 |
| serde (Rust crate) | 1.x | https://crates.io/crates/serde | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Serhat | 2026-12-10 |
| serde_json (Rust crate) | 1.x | https://crates.io/crates/serde_json | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Serhat | 2026-12-10 |
| wgpu (Rust crate, `render` gpu özelliği) | 31.x | https://crates.io/crates/wgpu | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Serhat | 2026-12-10 |
| pollster (Rust crate) | 0.x | https://crates.io/crates/pollster | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Serhat | 2026-12-10 |
| bytemuck (Rust crate) | 1.x | https://crates.io/crates/bytemuck | MIT OR Apache-2.0 OR Zlib | — | — | Evet | Hayır (lisans metni dağıtımda) | Serhat | 2026-12-10 |
| nalgebra (Rust crate, `fit`) | 0.33.x | https://crates.io/crates/nalgebra | Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Serhat | 2026-12-10 |

## Notlar

### FLAME 2023 Open (site okuması 2026-12-10)

- Lisans sayfasında iki lisans var: **Academic Model License** (FLAME 2017/2019/2020/2023, Blender eklentisi: ticari kullanım yasak) ve **Open Model License** (yalnız FLAME 2023 Open: ticari kullanım dahil). Yalnız `flame2023_Open.pkl` kullanılır; standart `flame2023.pkl` ve ondan dönüştürülmüş hiçbir dosya repoya/ürüne girmez.
- **Teknik koruma maddesi:** "You may not apply legal terms or technological measures that legally restrict others from doing anything the license permits." Bu yüzden FLAME 2023 Open model verisi (ve ondan doğrudan türetilen şablon/topoloji) **SAM-18 model paketi şifrelemesine sokulmaz** ve EULA'daki tersine mühendislik yasağı FLAME verisini kapsamaz. Şifreleme yalnız kendi eğittiğimiz modellere uygulanır.
- Kayıt sayfasındaki onay kutusu, ticari olmayan metni de içeren lisans sayfasına bağlanıyor; hangi indirmenin hangi lisansa tabi olduğunu açıkça söylemiyor. **ps-license@tue.mpg.de** adresinden ticari klinik yazılımı senaryosu için yazılı teyit alınacak.
- Sitede paket içeriği (köşe sayısı, UV, maskeler, landmark embedding, ifade tabanı) yazmıyor; indirme sonrası doğrulanacak. Lisans metninin tarihli kopyası `lisanslar/` altına konacak.
- **Doku lisansı (texturelicense.html):** FLAME doku modeli/doku uzayı (FFHQ'dan üretilmiş) **CC BY-NC-SA 4.0** → ticari kullanım yok, **ret**. FLAME 2023 Open indirmesinde doku/albedo dosyası çıkarsa kullanılmaz, repoya girmez. UV düzeni hakkında iki sayfada da bir şey yazmıyor: Open pakette UV yoksa ya da kaynağı belirsizse UV'yi **kendimiz üretiriz** (SER-2).
- Bu bir lisans okumasıdır, hukuki görüş değildir.
