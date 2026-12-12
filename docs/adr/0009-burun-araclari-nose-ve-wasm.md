# 0009 — Burun araçları: `nose` çekirdeği ve WASM

- Durum: önerildi
- Tarih: 2026-12-12
- Karar verenler: Sadık (SAD-4)

## Bağlam

Burun araçları (`dorsal_hump`, `tip_projection`, `tip_rotation`, `alar_width`, `bridge_width`, `nose_length`) hâlen `facemodel::rig::apply_tool` içinde uygulanır. Arayüzün düzenlemeleri sunucuya gitmeden etkileşimli uygulayabilmesi ve Rust ile aynı sonucu üretmesi gerekir. `nose` ile `facemodel` aynı katmandadır (2); bu yüzden `nose`, `facemodel`'a üretim bağımlılığı kuramaz ve iki uygulamanın ayrışma riski vardır. Çoklu araç düzenlemesinde sonucun düzenleme sırasına bağlı olmaması da gerekir.

## Karar

1. **Çoklu araç birleşimi.** Her yer değiştirme taban köşelerden hesaplanır ve rig sırasıyla toplanır; sonuç düzenleme sırasından bağımsızdır (bit düzeyinde araçlar daima rig sırasıyla toplanır). Aynı araç iki kez gelirse `duplicate_tool` hatasıdır. Kontrol köşesi garantisi (≤0,05 mm, ≤0,2°) araç tek başına uygulandığında geçerlidir; birlikte kullanımda etkiler toplanır.
2. **Çekirdek ve parite.** Hesaplama `naso-nose` içinde yaşar; `facemodel::rig::apply_tool` parite referansı olarak kalır. `nose`, `facemodel`'a yalnız test bağımlılığıyla bağlanır.
3. **Rig tipleri.** Rig tipleri geçici olarak `nose` içinde tanımlanır; JSON biçimi `docs/contracts/rig/README.md` ile aynıdır. Tiplerin `contracts`'a taşınması ADR 0005'in açık maddesidir.
4. **WASM.** Tarayıcı paketi `wasm-bindgen` ile üretilir; üretilen dosya commit'lenmez, CI derler. `wasm-bindgen-cli` sürümü `Cargo.lock`'taki `wasm-bindgen` sürümüyle (0.2.130) aynı tutulur.
5. **Sayı duyarlılığı.** Hesap rig köşelerinde `f64` ile yapılır; sonuç GLB'ye `glb_to_rig_vertex` eşlemesiyle aktarılır. Yer değiştirmesi 0 olan köşenin `f32` baytları korunur.
6. **Normaller.** Normallerin güncellenmesi SAD-5'in işidir; bu ADR kapsamında değildir.

## Sonuçlar

- Rust, WASM ve arayüz aynı rig JSON'unu ve aynı araç anlamını kullanır; `facemodel` referansı parite testleriyle korunur.
- Düzenleme sırası sonucu değiştirmez; aynı düzenleme kümesi bit düzeyinde aynı çıktıyı verir.
- **Risk:** API'de rig dosyasını indirme ucu henüz yok. `GeometryResult.rig_file_id` alanı var, ancak dosyayı döndüren bir yol tanımlı değil; WASM istemcisi rig JSON'unu bu uç gelene kadar başka bir kaynaktan almalıdır.
- Gerçek FLAME yüzeyinde kabul SAD-11'de yapılacaktır; bu ADR sentetik ve sözleşme fikstürleriyle sınırlıdır.
- `wasm-bindgen` ve `wasm-bindgen-cli`, lisans kaydına MIT OR Apache-2.0 olarak işlenir.

## Değerlendirilen alternatifler

- **Araçları sırayla uygulamak:** her araç önceki aracın çıktısı üzerinde çalışır; sonuç düzenleme sırasına bağlı olur ve aynı küme farklı sonuç verir. Reddedildi.
- **Elle yazılmış C ABI:** WASM sınırında `unsafe` kod ve elle bellek yönetimi gerektirir; proje kuralı `unsafe`'e yalnız gerekçeyle izin verir ve burada hazır bir alternatif var. Reddedildi.
- **Araçları TypeScript'te yeniden yazmak:** aynı geometri iki kod tabanında yaşar, parite kayar ve bakım ikiye katlanır. Reddedildi.
