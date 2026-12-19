# Lisans kaydı

Kurallar: [URUN_PLANI.md §4.1](URUN_PLANI.md#41-kurallar). Bu tabloya girmeyen hiçbir dış bileşen repoya eklenmez.
Belirsiz durum = ret. Lisans metinlerinin indirme tarihli kopyaları `lisanslar/` altına konur.

| Bileşen | Sürüm / commit | Kaynak URL | Kod lisansı | Ağırlık lisansı | Eğitim verisi ve lisansı | Ticari kullanım | Atıf yükümlülüğü | Kontrol eden | Tarih |
|---|---|---|---|---|---|---|---|---|---|
| FLAME 2023 Open (`FLAME2023Open.zip`, `flame2023_Open.pkl`) | indirildi 2026-12-10 (içerik doğrulandı, aşağıda) | https://flame.is.tue.mpg.de/modellicense.html | — | Open Model License (CC-BY-4.0 tabanlı) + ek koşullar: pornografik ve sahte/yanıltıcı/karalayıcı içerik yasak, sonuç raporlarken FLAME makalesine atıf | — (veri setleri kullanılmıyor; D3DFACS NC → **ret**) | **Evet** (lisans metni: "including commercial use"). Model dosyası ürün şifrelemesiyle kilitlenmez (bkz. not) | Evet: kaynak + lisans linki + değişiklik notu, ürün içi "Lisanslar / Atıflar" sayfası | Serhat (site okundu) | 2026-12-10 |
| thiserror (Rust crate) | 2.x | https://crates.io/crates/thiserror | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Serhat | 2026-12-10 |
| serde (Rust crate) | 1.x | https://crates.io/crates/serde | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Serhat | 2026-12-10 |
| serde_json (Rust crate) | 1.x | https://crates.io/crates/serde_json | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Serhat | 2026-12-10 |
| wgpu (Rust crate, `render` ve `refine` gpu özelliği) | 31.x | https://crates.io/crates/wgpu | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Serhat | 2026-12-10 |
| pollster (Rust crate) | 0.x | https://crates.io/crates/pollster | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Serhat | 2026-12-10 |
| bytemuck (Rust crate) | 1.x | https://crates.io/crates/bytemuck | MIT OR Apache-2.0 OR Zlib | — | — | Evet | Hayır (lisans metni dağıtımda) | Serhat | 2026-12-10 |
| nalgebra (Rust crate, `fit`) | 0.33.x | https://crates.io/crates/nalgebra | Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Serhat | 2026-12-10 |
| ts-rs + ts-rs-macros (Rust, yalnız geliştirme/test bağımlılığı) | 12.0.1 | https://crates.io/crates/ts-rs | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Samet | 2026-12-10 |
| i18next (npm, web) | 26.7.2 | https://www.npmjs.com/package/i18next | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-10 |
| react (npm, web) | 19.3.1 | https://www.npmjs.com/package/react | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-10 |
| react-dom (npm, web) | 19.3.1 | https://www.npmjs.com/package/react-dom | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-10 |
| react-i18next (npm, web) | 17.1.13 | https://www.npmjs.com/package/react-i18next | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-10 |
| react-router (npm, web) | 7.18.7 | https://www.npmjs.com/package/react-router | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-10 |
| three (npm, web) | 0.187.0 | https://www.npmjs.com/package/three | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-10 |
| @testing-library/dom (npm, web; yalnız geliştirme/test) | 10.4.2 | https://www.npmjs.com/package/@testing-library/dom | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-10 |
| @testing-library/jest-dom (npm, web; yalnız geliştirme/test) | 6.9.1 | https://www.npmjs.com/package/@testing-library/jest-dom | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-10 |
| @testing-library/react (npm, web; yalnız geliştirme/test) | 16.3.3 | https://www.npmjs.com/package/@testing-library/react | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-10 |
| @types/react (npm, web; yalnız geliştirme/test) | 19.3.3 | https://www.npmjs.com/package/@types/react | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-10 |
| @types/react-dom (npm, web; yalnız geliştirme/test) | 19.3.0 | https://www.npmjs.com/package/@types/react-dom | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-10 |
| @types/three (npm, web; yalnız geliştirme/test) | 0.187.0 | https://www.npmjs.com/package/@types/three | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-10 |
| @vitejs/plugin-react (npm, web; yalnız geliştirme/test) | 6.3.1 | https://www.npmjs.com/package/@vitejs/plugin-react | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-10 |
| jsdom (npm, web; yalnız geliştirme/test) | 29.1.1 | https://www.npmjs.com/package/jsdom | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-10 |
| typescript (npm, web; yalnız geliştirme/test) | 7.0.2 | https://www.npmjs.com/package/typescript | Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-10 |
| vite (npm, web; yalnız geliştirme/test) | 8.4.2 | https://www.npmjs.com/package/vite | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-10 |
| vitest (npm, web; yalnız geliştirme/test) | 4.1.12 | https://www.npmjs.com/package/vitest | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-10 |
| axum (Rust crate, `api`) | 0.8.x | https://crates.io/crates/axum | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Samet | 2026-12-12 |
| tokio (Rust crate, `queue`, `api`) | 1.54.x | https://crates.io/crates/tokio | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Samet | 2026-12-12 |
| tokio-stream (Rust crate, `api`) | 0.1.x | https://crates.io/crates/tokio-stream | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Samet | 2026-12-12 |
| tower-http (Rust crate, `api`) | 0.7.x | https://crates.io/crates/tower-http | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Samet | 2026-12-12 |
| tower (Rust crate, `api`, yalnız test) | 0.5.x | https://crates.io/crates/tower | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Samet | 2026-12-12 |
| http-body-util (Rust crate, `api`, yalnız test) | 0.1.x | https://crates.io/crates/http-body-util | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Samet | 2026-12-12 |
| tracing (Rust crate, `api`) | 0.1.x | https://crates.io/crates/tracing | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Samet | 2026-12-12 |
| tracing-subscriber (Rust crate, `api` ikilisi) | 0.3.x | https://crates.io/crates/tracing-subscriber | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Samet | 2026-12-12 |
| uuid (Rust crate, `queue`, rastgele iş kimliği) | 1.x | https://crates.io/crates/uuid | Apache-2.0 OR MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Samet | 2026-12-12 |
| anyhow (Rust crate, `api` ikilisi) | 1.x | https://crates.io/crates/anyhow | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Samet | 2026-12-12 |
| jsonschema (Rust crate, `api`, yalnız test: OpenAPI belgesine karşı yanıt doğrulaması) | 0.65.x | https://crates.io/crates/jsonschema | MIT | — | — | Evet | Hayır (yalnız geliştirme; ürüne girmez) | Samet | 2026-12-12 |
| getrandom (Rust crate, `store` anahtar üretimi, `api` klinik kimlik üretimi) | 0.4.x | https://crates.io/crates/getrandom | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Codex | 2026-12-12 |
| tar (Rust crate, `api`, hasta arşivini akışla yazma) | 0.4.46 | https://crates.io/crates/tar/0.4.46 | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Samet | 2026-12-13 |
| filetime (Rust crate, `tar` bağımlılığı) | 0.2.30 | https://crates.io/crates/filetime/0.2.30 | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Samet | 2026-12-13 |
| sha2 (Rust crate, `store`, yerel anahtar kaydının kimliği) | 0.11.x | https://crates.io/crates/sha2 | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Codex | 2026-12-12 |
| zeroize (Rust crate, `store`, `perceive`, anahtar tamponu) | 1.9.x | https://crates.io/crates/zeroize | Apache-2.0 OR MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Codex | 2026-12-12 |
| keyring-core (Rust crate, `store`) | 1.1.x | https://crates.io/crates/keyring-core | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Codex | 2026-12-12 |
| windows-native-keyring-store (`store`, Windows Credential Manager) | 1.1.x | https://crates.io/crates/windows-native-keyring-store | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Codex | 2026-12-12 |
| windows-sys (`host`, yalnız Windows ölçüm örneği için süreç bellek sayaçları) | 0.61.2 | https://crates.io/crates/windows-sys/0.61.2 | MIT OR Apache-2.0 | — | — | Evet | Hayır (yalnız geliştirme aracı) | Paket bildirimi | 2026-12-14 |
| windows (`imaging`, Media Foundation ve COM bağlayıcısı) | 0.62.2 | https://crates.io/crates/windows/0.62.2 | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Paket bildirimi | 2026-12-14 |
| objc2 ve objc2-foundation (`imaging`, AVFoundation nesne bağlayıcıları) | 0.6.5 / 0.3.2 | https://github.com/madsmtm/objc2 | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Paket bildirimi | 2026-12-14 |
| objc2-av-foundation, objc2-core-media, objc2-core-foundation, objc2-core-graphics, objc2-core-video, objc2-core-audio, objc2-core-audio-types ve dispatch2 (`imaging`, macOS video çözücüsü) | 0.3.2 / dispatch2 0.3.1 | https://github.com/madsmtm/objc2 | Zlib OR Apache-2.0 OR MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Paket bildirimi | 2026-12-14 |
| apple-native-keyring-store (`store`, macOS Keychain) | 1.0.x | https://crates.io/crates/apple-native-keyring-store | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Codex | 2026-12-12 |
| rusqlite + libsqlite3-sys (`store`, SQLite bağlayıcısı) | 0.44.x / 0.41.x | https://github.com/rusqlite/rusqlite | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Codex | 2026-12-12 |
| SQLite (`rusqlite` bundled) | 3.55.0 (`libsqlite3-sys` 0.41.0 ile) | https://www.sqlite.org/copyright.html | Kamu malı | — | — | Evet | Hayır | Codex | 2026-12-12 |
| chacha20poly1305 (`store`, `license`, `license-server`, kimlik doğrulamalı şifreleme) | 0.11.x | https://crates.io/crates/chacha20poly1305 | Apache-2.0 OR MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Codex | 2026-12-12 |
| tempfile (Rust crate, yalnız sentetik depo testleri) | 3.27.x | https://crates.io/crates/tempfile | MIT OR Apache-2.0 | — | — | Evet | Hayır (yalnız geliştirme; ürüne girmez) | Codex | 2026-12-12 |
| ed25519-dalek (Rust crate, `license`, model paketi imzası) | 3.0.x | https://crates.io/crates/ed25519-dalek | BSD-3-Clause | — | — | Evet | Hayır (lisans metni dağıtımda) | Claude (orkestratör) | 2026-12-12 |
| ort + ort-sys (Rust crate, `perceive`, ONNX Runtime bağlayıcısı; `load-dynamic`, derlemede ikili indirilmez) | 2.0.0-rc.15 | https://crates.io/crates/ort | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Claude (orkestratör) | 2026-12-12 |
| ONNX Runtime resmî ikili (CPU; macOS paketi CoreML dahil; CI ve kurulum paketinde) | 1.31.0 | https://github.com/microsoft/onnxruntime/releases/tag/v1.31.0 | MIT + ThirdPartyNotices | — | — | Evet | Evet ([lisans metni](lisanslar/onnxruntime-1.31.0-2026-12-12.txt) ve paketteki `ThirdPartyNotices.txt` kurulum paketine konur) | Claude (orkestratör) | 2026-12-12 |
| image (Rust crate, `imaging`; yalnız `jpeg` ve `png`) ve çözücü bağımlılıkları: png, zune-jpeg, zune-core, moxcms, pxfm, fdeflate, flate2, zlib-rs, miniz_oxide, simd-adler32, crc32fast, adler2, byteorder-lite | 0.25.10 | https://crates.io/crates/image | MIT OR Apache-2.0 (bağımlılıklar: MIT, Apache-2.0, BSD-3-Clause veya Zlib seçenekli) | — | — | Evet | Hayır (lisans metni dağıtımda) | Samet | 2026-12-12 |
| kamadak-exif + mutate_once (Rust crate, `imaging`, EXIF odak uzaklığı) | 0.6.2 / 0.1.2 | https://crates.io/crates/kamadak-exif | BSD-2-Clause | — | — | Evet | Hayır (lisans metni dağıtımda) | Samet | 2026-12-12 |
| DirectML.dll (yalnız `directml` cargo özelliğiyle; şu an dağıtılmıyor) | — | https://www.nuget.org/packages/Microsoft.AI.DirectML | Microsoft yazılım lisans koşulları (izin listesinde yok) | — | — | **Karar bekliyor**: özellik varsayılan kapalı | — | Claude (orkestratör) | 2026-12-12 |
| NVIDIA CUDA / cuDNN çalışma zamanı (yalnız `cuda` cargo özelliğiyle; şu an dağıtılmıyor) | — | https://docs.nvidia.com/cuda/eula/index.html | NVIDIA EULA (izin listesinde yok) | — | — | **Karar bekliyor**: özellik varsayılan kapalı | — | Claude (orkestratör) | 2026-12-12 |
| PyTorch (`ml/train`, çevrimdışı) | 2.12.0.dev20260408, `6b1da8d` | https://github.com/pytorch/pytorch/blob/6b1da8db53541ea06a7d5d6ca508938485bf1660/LICENSE | BSD-3-Clause | — | — | Evet | [Lisans metni](lisanslar/pytorch-2026-12-10.txt) | Codex | 2026-12-10 |
| ONNX (`ml/export`, çevrimdışı) | 1.21.0 | https://github.com/onnx/onnx/blob/v1.21.0/LICENSE | Apache-2.0 | — | — | Evet | [Lisans metni](lisanslar/onnx-2026-12-10.txt) | Codex | 2026-12-10 |
| ONNX Runtime Python (`ml/export`, çevrimdışı parite) | 1.27.0 | https://github.com/microsoft/onnxruntime/blob/v1.27.0/LICENSE | MIT | — | — | Evet | [Lisans metni](lisanslar/onnxruntime-2026-12-10.txt) | Codex | 2026-12-10 |
| MLflow (`ml/infra`, deney takibi) | 3.18.1 | https://github.com/mlflow/mlflow/blob/v3.18.1/LICENSE.txt | Apache-2.0 | — | — | Evet | [Lisans metni](lisanslar/mlflow-2026-12-11.txt) | Codex | 2026-12-11 |
| NumPy (`ml/`, çevrimdışı) | 1.26.4 | https://github.com/numpy/numpy/blob/v1.26.4/LICENSE.txt | BSD-3-Clause | — | — | Evet | Hayır (lisans metni dağıtımda) | Claude (orkestratör) | 2026-12-12 |
| SciPy (`ml/synth`, çevrimdışı) | 1.15.3 | https://github.com/scipy/scipy/blob/v1.15.3/LICENSE.txt | BSD-3-Clause | — | — | Evet | Hayır (lisans metni dağıtımda) | Claude (orkestratör) | 2026-12-12 |
| Pillow (`ml/synth`, `ml/train`, `ml/perceive`; çevrimdışı görüntü okuma/yazma) | 12.1.1 (ml/perceive: 13.0.0) | https://github.com/python-pillow/Pillow/blob/12.1.1/LICENSE | MIT-CMU (HPND) | — | — | **Karar bekliyor**: HPND izin listesinde açıkça yok (izin verici, MIT benzeri); yalnız çevrimdışı ML, ürüne girmez | Evet (lisans metni + telif bildirimi) | Claude (orkestratör) | 2026-12-12 |
| Poly Haven HDRI paketi (16 adet 1k .hdr, ml/synth) | indirildi 2026-12-12 (MD5/SHA-256 özeti `data/hdri/manifest.json` içinde) | https://polyhaven.com/hdris | — | — | CC0-1.0 (ortam haritası) | Evet | Hayır ([Lisans metni](lisanslar/cc0-1.0-2026-12-12.txt)) | Codex (site ve API doğrulandı) | 2026-12-12 |
| `wasm-bindgen` + `wasm-bindgen-cli` (Rust crate, `nose` WASM; CLI yalnız derleme aracı) | 0.2.130 | https://crates.io/crates/wasm-bindgen ; https://crates.io/crates/wasm-bindgen-cli | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-12 |
| MediaPipe Face Landmarker paketi (`face_landmarker.task`: BlazeFace short range + Face Mesh V2; SHA-256 `64184e229b263107bc2b804c6625db1341ff2bb731874b0bcc2fe6544e0bc9ff`) | float16/1, indirildi 2026-12-12 | https://storage.googleapis.com/mediapipe-models/face_landmarker/face_landmarker/float16/1/face_landmarker.task ; model kartları: [BlazeFace](https://storage.googleapis.com/mediapipe-assets/MediaPipe%20BlazeFace%20Model%20Card%20(Short%20Range).pdf), [Face Mesh V2](https://storage.googleapis.com/mediapipe-assets/Model%20Card%20MediaPipe%20Face%20Mesh%20V2.pdf) | — | Apache-2.0 (model kartları) | Google'ın kendi verisi (model kartında ayrıntı yok) | Evet | Evet (Apache-2.0 lisans metni ve bildirim kurulum paketine konur) | Claude (orkestratör) | 2026-12-12 |
| MediaPipe kanonik yüz modeli verisi (`face_landmarker.task` içindeki `geometry_pipeline_metadata_landmarks.binarypb`: 33 Procrustes noktası, ağırlığı ve koordinatı; `crates/perceive` içine sabit olarak gömülü) | float16/1, okundu 2026-12-13 | https://github.com/google-ai-edge/mediapipe/blob/master/LICENSE | Apache-2.0 | — | — | Evet | Evet (Apache-2.0 lisans metni ve bildirim kurulum paketine konur) | Claude (orkestratör) | 2026-12-13 |
| tensorflow-cpu (`ml/perceive`, çevrimdışı dönüşüm) | 2.15.1 | https://github.com/tensorflow/tensorflow/blob/v2.15.1/LICENSE | Apache-2.0 | — | — | Evet | Hayır (ürüne girmez) | Claude (orkestratör) | 2026-12-12 |
| tf2onnx (`ml/perceive`, TFLite → ONNX) | 1.16.1 | https://github.com/onnx/tensorflow-onnx/blob/v1.16.1/LICENSE | Apache-2.0 | — | — | Evet | Hayır (ürüne girmez) | Claude (orkestratör) | 2026-12-12 |
| ONNX + ONNX Runtime Python (`ml/perceive`, dönüşüm denetimi) | 1.16.2 / 1.20.1 | https://github.com/onnx/onnx ; https://github.com/microsoft/onnxruntime | Apache-2.0 / MIT | — | — | Evet | Hayır (ürüne girmez) | Claude (orkestratör) | 2026-12-12 |
| mediapipe (`ml/perceive`, yalnız parite referansı; bağımlılıkları OpenCV dahil dağıtılmaz) ve NumPy | 1.4.0 / 2.4.6 | https://github.com/google-ai-edge/mediapipe/blob/master/LICENSE ; https://numpy.org | Apache-2.0 / BSD-3-Clause | — | — | Evet | Hayır (ürüne girmez) | Claude (orkestratör) | 2026-12-12 |
| tauri, tauri-build, tauri-runtime-wry, wry, muda, tauri-plugin-single-instance (Rust, `desktop`) ve geçişli bağımlılıkları (MPL-2.0: cssparser, selectors) | 2.13.0 / 2.8.0 / 2.13.0 / 0.58.2 / 0.22.2 / 2.5.5 | https://github.com/tauri-apps/tauri ; https://github.com/tauri-apps/wry | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metinleri dağıtımda) | Claude (orkestratör) | 2026-12-12 |
| tao, webview2-com (Rust, `desktop`) | 0.38.0 / 0.39.1 | https://github.com/tauri-apps/tao ; https://github.com/wravery/webview2-rs | Apache-2.0 / MIT | — | — | Evet | Hayır (lisans metinleri dağıtımda) | Claude (orkestratör) | 2026-12-12 |
| tauri-plugin-updater (`desktop`, uygulama güncelleme imzası) | 2.14.1 | https://docs.rs/crate/tauri-plugin-updater/2.14.1 | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Paket bildirimi | 2026-12-14 |
| reqwest (`desktop`, TLS ile model indirme ve onaylı çökme bildirimi) | 0.13.5 | https://crates.io/crates/reqwest/0.13.5 | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Paket bildirimi | 2026-12-14 |
| semver ve url (güncelleme sürümü ve HTTPS adresi denetimi) | 1.0.28 / 2.5.9 | https://crates.io/crates/semver · https://crates.io/crates/url | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metinleri dağıtımda) | Paket bildirimi | 2026-12-14 |
| tokio-util (güncelleme sunucusunda dosya akışı) | 0.7.x | https://crates.io/crates/tokio-util | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Paket bildirimi | 2026-12-14 |
| target-lexicon (yalnız Linux derlemesinde system-deps üzerinden; ürüne girmez) | 0.13.5 | https://github.com/bytecodealliance/target-lexicon | Apache-2.0 WITH LLVM-exception (`deny.toml` istisnası) | — | — | Evet | Hayır | Claude (orkestratör) | 2026-12-12 |
| @tauri-apps/cli (npm, `desktop`; yalnız paketleme aracı) | 2.13.0 | https://www.npmjs.com/package/@tauri-apps/cli | MIT OR Apache-2.0 | — | — | Evet | Hayır (ürüne girmez) | Claude (orkestratör) | 2026-12-12 |
| Microsoft Edge WebView2 Runtime (Windows sistem bileşeni; dağıtılmaz, eksikse kurulum Microsoft'un indiricisini çalıştırır) | sistemdeki sürüm | https://developer.microsoft.com/microsoft-edge/webview2/ | Microsoft lisans koşulları (sistem bileşeni) | — | — | Evet | — | Claude (orkestratör) | 2026-12-12 |
| argon2 + password-hash, blake2, base64ct (Rust crate, `auth`, parola özeti) | 0.5.3 / 0.5.0 / 0.10.6 / 1.8.3 | https://crates.io/crates/argon2 | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Claude (orkestratör) | 2026-12-13 |
| hmac + sha1 (Rust crate, `auth`, TOTP) | 0.12.1 / 0.10.7 | https://crates.io/crates/hmac ; https://crates.io/crates/sha1 | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Claude (orkestratör) | 2026-12-13 |
| data-encoding (Rust crate, `auth` ve `link`, base32/base64/onaltılık) | 2.11.1 | https://crates.io/crates/data-encoding | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Claude (orkestratör) | 2026-12-13 |
| rustls + rustls-pki-types, rustls-webpki (Rust crate, `link`, TLS 1.3; kripto sağlayıcısı ring) | 0.23.49 / 1.16.0 / 0.103.17 | https://crates.io/crates/rustls | Apache-2.0 OR ISC OR MIT (rustls-webpki: ISC) | — | — | Evet | Hayır (lisans metni dağıtımda) | Claude (orkestratör) | 2026-12-13 |
| ring (rustls ve rcgen'in kripto sağlayıcısı) | 0.17.14 | https://crates.io/crates/ring | Apache-2.0 AND ISC | — | — | Evet | Hayır (lisans metni dağıtımda) | Claude (orkestratör) | 2026-12-13 |
| tokio-rustls (Rust crate, `link`) | 0.26.6 | https://crates.io/crates/tokio-rustls | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Claude (orkestratör) | 2026-12-13 |
| rcgen + time (Rust crate, `link`, öz imzalı sertifika) | 0.14.12 / 0.3.55 | https://crates.io/crates/rcgen | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Claude (orkestratör) | 2026-12-13 |
| hyper + hyper-util (Rust crate, `link`, bağlantı döngüsü) | 1.13.1 / 0.1.22 | https://crates.io/crates/hyper | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Claude (orkestratör) | 2026-12-13 |
| mdns-sd + flume, socket-pktinfo (Rust crate, `link`, mDNS keşfi) | 0.22.1 / 0.12.0 / 0.4.3 | https://crates.io/crates/mdns-sd | Apache-2.0 OR MIT (socket-pktinfo: MIT) | — | — | Evet | Hayır (lisans metni dağıtımda) | Claude (orkestratör) | 2026-12-13 |
| if-addrs (Rust crate, `link`, yerel ağ adresleri) | 0.15.0 | https://crates.io/crates/if-addrs | MIT OR BSD-3-Clause | — | — | Evet | Hayır (lisans metni dağıtımda) | Claude (orkestratör) | 2026-12-13 |
| qrcode (Rust crate, `link`, QR SVG; yalnız `svg`) | 0.14.1 | https://crates.io/crates/qrcode | MIT OR Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Claude (orkestratör) | 2026-12-13 |
| rustls-native-certs (Rust crate, `host`, işletim sistemi TLS kökleri) | 0.8.5 | https://crates.io/crates/rustls-native-certs | Apache-2.0 OR ISC OR MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Codex | 2026-12-13 |
| openssl-probe / schannel / security-framework + security-framework-sys (rustls-native-certs, platforma bağlı kök sertifika erişimi) | 0.2.2 / 0.1.31 / 3.7.0 / 2.17.0 | https://crates.io/crates/openssl-probe ; https://crates.io/crates/schannel ; https://crates.io/crates/security-framework | MIT OR Apache-2.0 (schannel: MIT) | — | — | Evet | Hayır (lisans metinleri dağıtımda) | Codex | 2026-12-13 |
| hyper + hyper-util + http-body-util (Rust crate, `host`, HTTP/1 lisans istemcisi; rustls/tokio-rustls ring ile) | 1.13.1 / 0.1.22 / 0.1.5 | https://crates.io/crates/hyper ; https://crates.io/crates/http-body-util | MIT | — | — | Evet | Hayır (lisans metinleri dağıtımda) | Codex | 2026-12-13 |
| hyper, hyper-util, http-body-util, mdns-sd, rustls, rustls-webpki, tokio-rustls, axum, sha2, data-encoding, getrandom, zeroize (Rust crate'ler, `seat`: koltuk istemcisi, sabitlenmiş TLS, yerel vekil, mDNS ile ana bilgisayar bulma; ADR 0022). Yeni bileşen değil: yukarıdaki satırlardaki sürümlerin yeni kullanımı | kayıtlı satırlardaki sürümler | yukarıdaki satırlara bakın | MIT / MIT OR Apache-2.0 / Apache-2.0 OR MIT / ISC (rustls-webpki) | — | — | Evet | Hayır (lisans metinleri dağıtımda) | Samet (Claude orkestratör) | 2026-12-18 |
| actions/download-artifact (GitHub Actions, MSI kurulum sınaması) | v8 | https://github.com/actions/download-artifact/blob/v8/LICENSE | MIT | — | — | Evet | Hayır (yalnız CI) | Samet | 2026-12-13 |
| libglvnd çalışma zamanı (`libegl1`, `libgles2`, `libgl1`, MediaPipe parite koşucusu) | Ubuntu sistem paketleri | https://gitlab.freedesktop.org/glvnd/libglvnd | MIT (çalışma zamanı) | — | — | Evet | Hayır (yalnız CI) | Samet | 2026-12-13 |
| react-native (npm, mobile üretim) | 0.89.1 | https://www.npmjs.com/package/react-native | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-19 |
| react (npm, mobile üretim) | 19.3.0 | https://www.npmjs.com/package/react | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-19 |
| react-native-vision-camera (npm, mobile üretim) | 5.2.5 | https://www.npmjs.com/package/react-native-vision-camera | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-19 |
| react-native-nitro-modules (npm, mobile üretim) | 0.37.2 | https://www.npmjs.com/package/react-native-nitro-modules | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-19 |
| react-native-nitro-image (npm, mobile üretim) | 0.15.2 | https://www.npmjs.com/package/react-native-nitro-image | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-19 |
| react-native-keychain (npm, mobile üretim) | 11.0.0 | https://www.npmjs.com/package/react-native-keychain | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-19 |
| react-native-safe-area-context (npm, mobile üretim) | 5.x | https://www.npmjs.com/package/react-native-safe-area-context | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-19 |
| React Native geliştirme araçları: @react-native-community/cli, @react-native/* ön ayarları, babel, jest, eslint, prettier, typescript (npm, yalnız geliştirme) | çeşitli | https://www.npmjs.com/package/@react-native-community/cli ; https://www.npmjs.com/package/typescript | MIT / Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-19 |
| com.google.zxing:core (Gradle, `mobile` Android QR çözme) | 3.5.3 | https://central.sonatype.com/artifact/com.google.zxing/core/3.5.3 | Apache-2.0 | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-19 |
| qrcode (npm, web) | 1.5.4 | https://www.npmjs.com/package/qrcode | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-19 |
| @types/qrcode (npm, web; yalnız geliştirme) | — | https://www.npmjs.com/package/@types/qrcode | MIT | — | — | Evet | Hayır (lisans metni dağıtımda) | Sadık | 2026-12-19 |

SAM-4'te eklenen Rust bağımlılıklarının MIT lisans metinleri kayda eklendi. [Lisans metinleri](lisanslar/sam4-2026-12-12.txt)

## Notlar

### Çekim uygulaması (mobile) bağımlılıkları

868 paketlik ağaçta izin listesinde olmayan lisanslar yalnız derleme/paketleme araçlarında (Metro, CLI) görülür ve uygulamayla dağıtılmaz: `0BSD` (`jsc-safe-url`), `Python-2.0` (`argparse`), `BlueOak-1.0.0` (`graceful-fs`, `minimatch`). Lisansı belirtilmemiş `exit` yalnız geliştirme bağımlılığıdır. Ekip kararı bekleniyor (web'deki MIT-0/BlueOak kararıyla birlikte).

### FLAME 2023 Open (site okuması 2026-12-10)

- Lisans sayfasında iki lisans var: **Academic Model License** (FLAME 2017/2019/2020/2023, Blender eklentisi: ticari kullanım yasak) ve **Open Model License** (yalnız FLAME 2023 Open: ticari kullanım dahil). Yalnız `flame2023_Open.pkl` kullanılır; standart `flame2023.pkl` ve ondan dönüştürülmüş hiçbir dosya repoya/ürüne girmez.
- **Teknik koruma maddesi:** "You may not apply legal terms or technological measures that legally restrict others from doing anything the license permits." Bu yüzden FLAME 2023 Open model verisi (ve ondan doğrudan türetilen şablon/topoloji) **SAM-18 model paketi şifrelemesine sokulmaz** ve EULA'daki tersine mühendislik yasağı FLAME verisini kapsamaz. Şifreleme yalnız kendi eğittiğimiz modellere uygulanır.
- Kayıt sayfasındaki onay kutusu, ticari olmayan metni de içeren lisans sayfasına bağlanıyor; hangi indirmenin hangi lisansa tabi olduğunu açıkça söylemiyor. **ps-license@tue.mpg.de** adresinden ticari klinik yazılımı senaryosu için yazılı teyit alınacak.
- **Paket içeriği (indirildi 2026-12-10):** `FLAME2023Open.zip` → `flame2023_Open.pkl` (53 MB) + `FLAME2023_Open Readme.pdf`. Readme: "FLAME2023_Open is available under a Creative Commons Attribution 4.0 International License"; bilimsel yayında FLAME makalesine (Li, Bolkart, Black, Li, Romero, SIGGRAPH Asia 2017) atıf istenir; soru adresi flame@tuebingen.mpg.de.
- pkl içinde: `v_template` 5023 köşe, `f` 9976 yüz, 5 eklem (`kintree_table`, `J_regressor` CSC seyrek, `weights`, `posedirs` 36), `shapedirs` 400 = 300 şekil + 100 ifade (`supr_expression_metadata`: ifade kaynağı SUPR_head, son 100 bileşen). **UV, bölge maskesi, landmark embedding ve doku/albedo yok** → UV, maskeler ve landmark'lar kendi geometrik analizimizle üretilir (clean room). Mesh: kafa 3931 köşe + iki ayrı göz küresi (546'şar), boyun altı açık, sargı dışa.
- pkl yalnız numpy dizileri ve `scipy.sparse.csc_matrix` içerir; `ml/facemodel/flame_to_nfm.py` izin listeli okuyucuyla (scipy/chumpy gerekmeden) yükler. Rust ↔ Python LBS paritesi gerçek modelde < 1e-9 m (`crates/facemodel/tests/parity.rs`, dosya yoksa atlanır).
- Lisans metninin tarihli kopyası: [Lisans metni](lisanslar/flame-2023-open-2026-12-12.txt).
- **Doku lisansı (texturelicense.html):** FLAME doku modeli/doku uzayı (FFHQ'dan üretilmiş) **CC BY-NC-SA 4.0** → ticari kullanım yok, **ret**. FLAME 2023 Open indirmesinde doku/albedo dosyası çıkarsa kullanılmaz, repoya girmez. UV düzeni hakkında iki sayfada da bir şey yazmıyor: Open pakette UV yoksa ya da kaynağı belirsizse UV'yi **kendimiz üretiriz** (SER-2).
- Bu bir lisans okumasıdır, hukuki görüş değildir.

### Web (npm) bağımlılıkları

- Tabloda yalnız doğrudan bağımlılıklar var; dolaylı bağımlılıklar `web/package-lock.json` üzerinden `web/scripts/check-licenses.mjs` (`npm run licenses`) ile denetlenir. İzin listesi CLAUDE.md §4 ile aynıdır.
- 2026-12-10 denetimi: 175 paket; MIT 126, Apache-2.0 26, MPL-2.0 12 (lightningcss, Vite'ın CSS aracı, yalnız geliştirme), ISC 3, BSD-2-Clause 2, BSD-3-Clause 2, CC0-1.0 1.
- **Ekip onayı bekleyen istisnalar (yalnız geliştirme/test, ürünle dağıtılmaz):** `@csstools/color-helpers` ve `@csstools/css-syntax-patches-for-csstree` (MIT-0, jsdom üzerinden), `lru-cache` (BlueOak-1.0.0). İkisi de MIT'den daha serbest, atıf gerektirmeyen lisanslardır; izin listesinde yazılı olmadıkları için betikte yalnız `dev` paketlere uygulanan geçici istisna olarak tutulur. Üretim bağımlılığında çıkarlarsa betik hata verir. Karar: izin listesine eklenmesi ya da bağımlılığın değiştirilmesi.
- Bu bir lisans okumasıdır, hukuki görüş değildir.

### Poly Haven CC0 HDRI Paketi (2026-12-12)

- Kaynak: `https://polyhaven.com/hdris` ve `https://polyhaven.com/license` ("Our assets are all licensed as CC0", ticari kullanım dahil, atıf zorunlu değil).
- İndirme betiği: `ml/synth/download_hdri_cc0.ps1` → `data/hdri/*_1k.hdr` (16 dosya, `32-bit_rle_rgbe`, `-Y 512 +X 1024`) ve `data/hdri/manifest.json` (Git dışı).
- Seçilen 16 asset ID ve kategorileri:
  - **Stüdyo / yumuşak ışık (`studio`, 5 adet):** `studio_small_08`, `studio_small_09`, `photo_studio_01`, `white_studio_06`, `brown_photostudio_04`
  - **Klinik / ofis / oda / pencere ışığı (`clinic_office_indoor`, 5 adet):** `hospital_room`, `surgery`, `poly_haven_studio`, `small_empty_room_3`, `lebombo`
  - **Sıcak / loş iç mekan (`warm_dim_indoor`, 3 adet):** `comfy_cafe`, `warm_restaurant_night`, `hotel_room`
  - **Dış mekan gün ışığı / kapalı hava (`outdoor`, 3 adet):** `urban_courtyard_02`, `museumplein`, `wide_street_01`
