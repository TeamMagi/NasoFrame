# Veri sözleşmeleri

ORT-2 sözleşme atölyesinin çıktıları burada durur: her sözleşmenin açıklaması ve örnek fikstür dosyası.
Kodun tek kaynağı `crates/contracts`; bu klasör insan tarafından okunan açıklama + fikstürlerdir.
Kurallar: [URUN_PLANI.md §3.4](../URUN_PLANI.md#34-veri-sözleşmeleri).

## Sözleşmeler

| Ad | Rust modülü | Fikstür |
|---|---|---|
| job_request | `job` | `job_request/example.json` |
| job_status | `job` | `job_status/example.json` |
| progress_event | `job` | `progress_event/example.json` |
| capture_validation | `capture` | `capture_validation/example.json` |
| geometry_result | `geometry` | `geometry_result/example.json` |
| edit_document | `edit` | `edit_document/example.json` |
| model_manifest | `model` | `model_manifest/example.json` |
| patient | `patient` | `patient/example.json` |
| consent | `patient` | `consent/example.json` |
| session | `patient` | `session/example.json` |
| audit_entry | `patient` | `audit_entry/example.json` |
| rig | `naso-facemodel` (`rig`) | [`rig/`](rig/README.md) |
| topology | `naso-facemodel` (`topology`) | [`topology/`](topology/README.md) |

Aşama arayüzü (`Stage`, `Artifacts`, `CancelToken`) `stage` modülündedir; JSON değil Rust arayüzü olduğu için fikstürü yoktur.

TypeScript tipleri `crates/contracts/bindings/` altında üretilir; elle düzenlenmez. Yeniden üretmek için `cargo test --workspace` çalıştırın.

Bir sözleşme değişikliği yeni bir `schema_version` ve ADR gerektirir; değişiklik için iki onay alınmalıdır.
