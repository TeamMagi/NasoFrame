# Mimari: crate katmanları

Ayrıntı: [URUN_PLANI.md §3](URUN_PLANI.md#3-mimari). Bağımlılık yönü yalnız aşağıdan yukarıya doğrudur;
alt katman üst katmanı bilmez. Crate'ler arası bağımlılık, gerçekten kullanıldığı PR'da eklenir.

| Katman | Crate'ler | Bağımlı olabileceği katmanlar |
|---|---|---|
| 0 — Sözleşme | `contracts` | — |
| 1 — Temel | `mesh`, `queue`, `store`, `license`, `link` | 0. `queue`, kalıcı gerçekleme için `store`'u da kullanır |
| 2 — Biçim / model | `glb`, `facemodel`, `render`, `nose` | 0–1 |
| 3 — Algı / görüntü | `imaging`, `perceive` | 0–2 |
| 4 — Rekonstrüksiyon | `fit` → `refine` | 0–3 |
| 5 — Uygulama çekirdeği | `worker`, `api` | 0–4 |
| 6 — Masaüstü ana süreci | `host` (depolar, işleme hattı ve yerel API) | 0–5 |
| 7 — Uygulamalar | `desktop/` (Tauri, klinik bilgisayarı) | 0–6 |

Çekim uygulaması (`mobile/`, React Native) Rust crate'lerine bağlanmaz; yalnız `link`'in LAN protokolüyle ve `contracts`'tan üretilen TS tipleriyle konuşur.

## Tasarım kuralları

- Aşamalar (`ingest`, `perceive`, `fit`, `refine`, `texture`, `package`) `contracts` içindeki ortak `Stage` trait'ini uygular; `worker` bunları yalnız trait üzerinden çağırır (somut tipe bağlanmaz).
- Dış bağımlılıklar (ONNX Runtime, wgpu, depolama, kuyruk) trait arkasında soyutlanır; testlerde sahte uygulamayla değiştirilebilir.
- Her crate'in public API'si `lib.rs`'ten yeniden dışa aktarılır; iç modüller `pub(crate)`.
- Hata tipleri crate başına `thiserror` ile tanımlanır; `anyhow` yalnız ikililerde (`api`, `worker`).
- Crate adları `naso-` önekiyle, klasör adları öneksiz.
