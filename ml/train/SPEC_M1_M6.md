# GOR-6 (M1 v1) ve GOR-7 (M6) eğitim / dışa aktarma spesifikasyonu

Sözleşmeler: `ml/train/m1.py`, `ml/export/m1.py`, `ml/synth/SPEC.md` (snapshot biçimi), `ml/infra/mlflow_session.py`,
`ml/infra/gpu_smoke.py`, `models/README.md`.

Kısıtlar: yalnız sentetik veri; yeni dış paket veya önceden eğitilmiş ağırlık yok (DINOv2 vb. ileride, lisans kaydından sonra);
MLflow'a görüntü/ONNX yüklenmez (`guard_artifact`); ağırlık ve paketler Git dışında (`data/`, `models/<ad>/<sürüm>/`).
Mevcut `ml/train/m1.py` ve `ml/export/m1.py` (NASOM1V1 provası) değiştirilmez.

## 1. Ortak modüller

### `ml/train/synth_dataset.py`
- `SnapshotSample` (dataclass): `sample_id`, `split`, `rgb_path`, `labels_path`, `camera: dict`, `params: dict`, `landmarks_2d: dict`.
- `load_synth_snapshot(snapshot: Path, verify_hashes: bool = True) -> tuple[dict, list[SnapshotSample]]`: `manifest.json` +
  `samples.jsonl`; her örnekte `source == "synthetic"` ve `consent_ref is None` zorunlu; `verify_hashes` ise sha256 doğrulanır.
- `compute_face_crop(landmarks_2d, mask, h, w, margin=0.25, *, policy="landmark_first") -> (x0, y0, x1, y1)`:
  `"landmark_first"` (varsayılan) görünür landmark'ları (yoksa maske kutusunu), `"mask_first"` ise maske kutusunu (boşsa
  görünür landmark'ları, o da yoksa tam görüntüyü) merkezli kare kutu seçer; taşma kenar dolgusuyla.
- `crop_and_resize(rgb_u8, labels, crop_box, size) -> dict[str, np.ndarray]`: rgb bilinear `[0,1]` float32; `cam_normal` bilinear +
  yeniden birimleştirme (arka plan 0); `uv` bilinear; `mask`, `region_seg` nearest.
- `SynthM1Dataset`, `SynthM6Dataset` (`torch.utils.data.Dataset`): deterministik artırma (`seed + epoch`); M1 hafif parlaklık/kontrast;
  M6 kontrollü bulanıklık/pozlama + yatay aynalama (aynalamada `left_* ↔ right_*` takası).
- Hem **M1** hem **M6** kırpması `compute_face_crop(..., policy="mask_first")` çağrısıyla **maske öncelikli**: gerçek FLAME 2023 Open'ın 4 referans landmark'ı profil veya örtülü
  görünümlerde çöktüğü için kutu maskeden hesaplanır; `landmarks` yalnızca maske boşsa yedek olarak kullanılır.
  M6 doğrulama kalite bozulması epoch ve okuma sırasından bağımsız sabit tohumludur (%50 bozulma); doğrulamada yatay aynalama yoktur.

### `ml/train/tracking.py`
- `log_model_run(tracking_uri, experiment, params, metrics, json_artifacts: dict[str, dict | str]) -> str`:
  `validate_tracking_uri` + `isolated_mlflow_env()` + `require_proxied_artifacts`; her artifact için `guard_artifact`;
  yalnız `metrics.json`, `manifest.json`, `io_schema.json`, `preprocess.json`, `MODEL_CARD.md`. mlflow tembel import.

### `ml/export/package.py`
- `PackageSpec` (dataclass): `model_name`, `version`, `dataset_version`, `seed`, `io_schema: dict`, `preprocess: dict`,
  `metrics: dict`, `extra_notes: str = ""`, `template_source: str = "sentetik (belirtilmedi)"`, `contract_manifest: dict | None = None`.
- `export_onnx_with_parity(module, example_input, input_names, output_names, out_onnx, test_inputs, dynamic_axes=None,
  fp16=False, atol=1e-4) -> dict`: geçici dizinde `torch.onnx.export(opset_version=17, dynamo=False)` + `onnx.checker`,
  atomik taşıma; ORT ile `max_abs_error`; CPU (varsa CUDA) tek görüntü gecikmesi medyan/p95 ms.
  `fp16=True`: `module.half()` + giriş/çıkışta FP32↔FP16 Cast sarmalayıcısı (ek paket yok); varsayılan tolerans FP32 için
  `1e-4`, FP16 için `1e-2` (veya çıktı başına `atol` eşlemi; M1 FP16 toleransları: `normal 5e-2`, `uv 2e-2`, `confidence 5e-2`).
- `write_model_package(out_root, spec, onnx_path, fp16_onnx=None) -> Path`: `<out_root>/<model_name>/<version>/` altına atomik:
  `<model_name>.onnx`, (varsa) `<model_name>_fp16.onnx`, `io_schema.json`, `preprocess.json`, `metrics.json`,
  (`contract_manifest` varsa) `manifest.json` (`ModelManifest schema_version: 1`), `MODEL_CARD.md`
  (amaç, yalnız sentetik eğitim, veri sürümü, tohum, metrikler, gecikme, lisanslar, bilinen sınırlar) ve `package.json`.

## 2. GOR-6 — M1 v1 (`ml/train/m1_v1.py`, `ml/export/m1_v1.py`)

- `M1UNet`: sıfırdan 4 seviyeli U-Net (`3→32→64→128→256`; blok = 2×(Conv3×3+BN+SiLU); MaxPool2d(2); bilinear upsample + skip).
  1×1 conv → 6 kanal: `normal` (`[0,0,-1]` artığı + L2 birimleştirme, `clamp_min(1e-6)`), `uv` (sigmoid), `mask_logits`.
  `M1V1Inference` sarmalayıcı: `confidence = sigmoid(mask_logits)`.
- `m1_v1_loss`: ön planda `L_normal = mean(w * (1 - dot))` (burun bölgesi `w=2`, diğer ön plan 1), `L_uv = SmoothL1(beta=0.02)`;
  tüm piksellerde `L_mask = BCEWithLogits + Dice`; toplam `L_normal + 2 L_uv + L_mask`.
- `train_m1_v1`: AdamW(1e-3, wd 1e-4) + CosineAnnealingLR; CUDA'da AMP fp16 + GradScaler; `clip_grad_norm_(1.0)`;
  en iyi doğrulamaya göre checkpoint (`schema_version: 2`, `arch: "m1_unet_v1"`, veri sürümü, tohum).
- `evaluate_m1_v1`: `normal_angle_mean_deg`, `normal_angle_median_deg`, `uv_l2_px` (= ‖Δuv‖·crop_size),
  `uv_mm_est` (= ‖Δuv‖·140), `mask_iou` (confidence ≥ 0.5).
- ONNX: giriş `rgb [B,3,256,256]` float32 `[0,1]`; çıkışlar `normal [B,3,256,256]`, `uv [B,2,256,256]`, `confidence [B,1,256,256]`.
  `--fp16` → `m1_fp16.onnx`; GPU hedefi tek görüntü < 50 ms (tek iş parçacıklı CPU ~156 ms ölçüldü).

M1 v1 her epoch sonunda, en iyi checkpoint güncellemesi ve scheduler adımından sonra `<out>.state.pt`
(ör. `m1.pt.state.pt`) dosyasını geçici dosya + `os.replace` ile atomik olarak yazar. Bu dosya tamamlanan epoch'u,
model/AdamW/scheduler/GradScaler durumlarını, en iyi metrikleri ve epoch'u, epoch metrik geçmişini, eğitim
argümanlarını ve Python/NumPy/torch CPU-CUDA ile her iki DataLoader generator'ının RNG durumlarını içerir;
en iyi checkpoint biçimi değişmez. `--resume` dosya varsa son tamamlanan epoch'un ardından devam eder;
`epochs` dahil eğitim argümanları, snapshot/çıktı yolları, `tracking_uri` ve veri sürümü eşleşmelidir
(uyuşmazlık Türkçe hatadır); `device` ve `num_workers` değişebilir. Aynı aygıt ve hesaplama koşullarında
kesintisiz koşuyla aynı sonuç hedeflenir. Dosya yoksa sıfırdan başlar; `--resume` olmadan mevcut durumun
üzerine sıfırdan yazılır. Başarı sonunda durum dosyası korunur; tamamlanmış kayıtta `--resume`
“zaten tamamlandı” mesajıyla eğitim veya MLflow kaydı yapmadan 0 döner. Normal koşu ve devam koşusunda
epoch logları ile eğitim sonundaki MLflow davranışı korunur.

## 3. GOR-7 — M6 (`ml/train/m6.py`, `ml/export/m6.py`)

- Açı (`POSE_CLASSES`, 6): `yaw_deg`, `pitch_deg` kamera konumundan (`eye_world - target_world`, yüz +Z'ye bakar):
  `basal (0)`: kamera aşağıdan, burun altını görür (`pitch_deg <= -18`, yani kamera yüzün altında — sampling.py'deki pitch işaretine
  göre doğrula ve dokümante et); `frontal (1)`: `|yaw| < 15`; `left_3_4 (2)`: kamera kişinin solunda (`+X`), `15 <= |yaw| <= 45`;
  `right_3_4 (3)`: sağda, `15..45`; `left_profile (4)`: solda `> 45`; `right_profile (5)`: sağda `> 45`. Basal önceliklidir.
- Kalite (`QUALITY_CLASSES`, 4): `acceptable (0)`, `blurry (1)` (toplam bulanıklık σ ≥ 1.5 px; artırma GaussianBlur 1.8–3.5),
  `overexposed (2)` (pozlama çarpanı ≥ 1.6 veya ≥ 0.98 piksel oranı ≥ 0.15), `underexposed (3)` (çarpan ≤ 0.45 veya ortalama ≤ 0.20).
  Eğitimde örneklerin %50'si ham, %50'si tek bir bozulma sınıfına deterministik kaydırılır.
- `M6Net` (`arch: "m6_net_v2"`): giriş `[B,3,128,128]`; 5 aşama (Conv3×3 stride 2 + BN + SiLU + Conv3×3 + BN + SiLU;
  `3→24→48→96→128→128`), 128 px'te 4×4 uzamsal çıktı ve 187 px alıcı alanı. Poz kafası 4×4 ızgarayı düzleştirir
  (`AdaptiveAvgPool2d(4)` yalnız farklı giriş boyutunda); kalite kafası GAP kullanır; Dropout(0.2) + iki kafa
  (`pose_logits: 6`, `quality_logits: 4`). 128 px yolunda uzamsal havuz kullanılmaz, çünkü
  `adaptive_avg_pool2d_backward_cuda` deterministik değildir. Eski `m6_net_v1` checkpoint'leri dışa aktarmada reddedilir.
- Kayıp: `CrossEntropy(label_smoothing=0.05)` toplamı. Metrikler: `pose_accuracy`, `quality_accuracy`, `pose_macro_f1`,
  `quality_macro_f1`, `pose_confusion_matrix` (6×6), `quality_confusion_matrix` (4×4).
- ONNX: giriş `rgb [B,3,128,128]`; çıkışlar `pose_probs [B,6]`, `quality_probs [B,4]` (softmax);
  `io_schema.json` içinde `capture_contract_mapping` (`pose` ve `quality` yakalama sözleşmesi eşlemesi);
  CLI/dışa aktarma seçenekleri `--snapshot`, `--parity-samples` (`export_m6(..., parity_samples=16)`), `--fp16`.

## 4. İş paketleri

1. Paralel: P1 `synth_dataset.py`; P2 `export/package.py` + `train/tracking.py`; P3 `M1UNet` + kayıp + metrik çekirdeği;
   P4 `derive_m6_labels` + `M6Net` + metrik çekirdeği.
2. Paralel: `m1_v1.py` tam eğitim CLI; `m6.py` tam eğitim CLI.
3. Paralel: `export/m1_v1.py`; `export/m6.py` (paket + model kartı + parite + FP16).
4. Gerçek koşu: GOR-4 snapshot'ı ile CUDA eğitimi, paket, MLflow kaydı.

## 5. Kabul testleri (CPU, toplam < 60 sn)

Testler geçici klasörde 16 adet 64×64 sentetik snapshot karesi üretir (gerçek dosya gerekmez).
- `test_synth_dataset.py`: tek bayt bozulma → `ValueError`; kırpma sonrası normal normu `1 ± 1e-4`, maske `{0,1}`.
- `test_m1_v1.py`: 12 train / 4 val, birkaç epoch → doğrulama kaybı azalır; ONNX parite `< 1e-4`; paket dosyaları eksiksiz.
- `test_m6.py`: etiket türetme sınırları; kısa eğitim → kayıp azalır; karışıklık matrisi toplamı = doğrulama adedi;
  parite `< 1e-5`; paket eksiksiz.
- `test_package.py`: `guard_artifact("x.jpg")` reddi; paket ve model kartı alanları.

## 6. Kararlar

- Sol/sağ: `left_*` = kamera kişinin sol tarafında (`(eye - target)_x > 0`); ilk gerçek snapshot'ta görsel kontrol.
- FP16: ek paket yok; `half()` + Cast sarmalayıcı.
- `uv_mm_est` ikincil yaklaşık metrik; birincil `uv_l2_px`.
