# GOR-5 — Sentetik veri hattı v2 spesifikasyonu

v1 (`SPEC.md`) üzerine kurulur. Yalnız numpy, scipy, Pillow, torch ve stdlib; dış varlık veya yeni paket yok.
Saç, gözlük, şapka/bant, kaş/kirpik, kıyafet, arka plan ve örtücüler prosedüreldir. Birimler ve eksenler v1 ile aynı.

## 0. Bağlayıcı geriye uyumluluk kuralları

1. **v1 değişmez:** v1 API'leri (`sample_params`, `generate_skin_texture(params=None)`, `rasterize_mesh`, `render_and_label`,
   `generate_dataset` v1 yapılandırması) aynı girdiyle bayt-birebir aynı çıktıyı üretmeye devam eder. v2 davranışı yeni
   fonksiyonlar veya açık bayraklarla (`SynthConfig.version == 2`) gelir. v1 testleri değiştirilmeden geçmelidir.
2. `labels.npz` içindeki `cam_normal`, `uv`, `depth`, `mask`, `region_seg` v1 ile aynı anlamdadır; v2 yalnız yeni anahtar
   ekler (`seg`, `occlusion`).
3. `ml/train/synth_dataset.py` v2 sürümlerini değişmeden okuyabilmelidir (kök `manifest.json` + `samples.jsonl` + göreli `paths`).

## 1. Paketler

| Paket | Modül | Sorumluluk |
|---|---|---|
| P0 | `scene.py` (yeni) | Ortak `SceneMesh` dataclass ve `SEG_CLASSES` tablosu |
| P1 | `sampling.py` (ek) | `SampleParamsV2`, `sample_params_v2`: bazal genişletilmiş pitch, aksesuar/kaş/kıyafet, çoklu ışık/flaş, artırma |
| P2 | `texture.py` (ek) | Kaş/kirpik UV maskesi ve dokusu, saç tel dokusu + alfa |
| P3 | `accessories.py` (yeni) | Saç kabuğu, parametrik gözlük (çerçeve + cam), şapka/bant, yaka/kıyafet ağları, `assemble_scene` |
| P4 | `lighting.py` (ek) | Nokta/alan ışıkları, kamera konumlu flaş, gölge görünürlüğü, `shade_surface` |
| P5 | `augment.py` (yeni) | Prosedürel arka plan, renk/pozlama, hareket bulanıklığı, 2B kısmi örtücü |
| P6 | `raster.py` (ek) | Çoklu ağ z-buffer (`rasterize_scene`), alfa kesme, cam katmanı, gölge haritası |
| P7 | `labels.py` (ek) | `render_and_label_v2`: çoklu ağ gölgelendirme, artırma, `seg`, `occlusion`, M1 uyumlu etiketler |
| P8 | `pipeline.py` (ek) | Çok işlemli üretim, shard düzeni, v2 manifest, `verify_dataset` v2 |

## 2. API

### `scene.py`
```python
SEG_CLASSES = ("background", "skin", "nose", "lips", "eye", "eyebrow", "hair", "ear", "glasses", "clothing", "occluder")

@dataclass(frozen=True)
class SceneMesh:
    name: str                          # "face" | "hair" | "glasses_frame" | "glasses_lens" | "hat" | "clothing"
    vertices_world: np.ndarray         # (M, 3) float64, m
    normals_world: np.ndarray          # (M, 3) float64, birim
    uv: np.ndarray                     # (M, 2) float64 [0, 1]
    faces: np.ndarray                  # (F, 3) int32
    seg_id: int                        # SEG_CLASSES indeksi (face için piksel bazında region'dan türetilir)
    region_ids: np.ndarray             # (M,) uint8 (yalnız face > 0)
    is_face: bool
    alpha: float = 1.0                 # cam [0.15, 0.7]
    albedo_rgb: tuple[float, float, float] = (0.2, 0.2, 0.2)
    roughness: float = 0.5

def face_scene_mesh(mesh: EvaluatedMesh) -> SceneMesh   # v1 EvaluatedMesh → SceneMesh(is_face=True, seg_id=1)
```

### `sampling.py`
```python
@dataclass(frozen=True)
class SampleParamsV2(SampleParams):
    pitch_deg: float                   # [-50, 25]; ~%25 bazal [-50, -18), ~%75 [-18, 25]
    yaw_deg: float                     # [-95, 95]
    hair_params: dict[str, float]      # style, length_m, offset_m, density, color_r/g/b, enabled
    glasses_params: dict[str, float]   # enabled, style, frame_r_m, lens_alpha, tint_r/g/b
    hat_params: dict[str, float]       # enabled, style (0 cap | 1 beanie | 2 band), height_m
    brow_params: dict[str, float]      # thickness, arch, density, lash_density
    clothing_enabled: bool
    light_params: dict[str, float]     # n_lights, flash_enabled, flash_intensity, shadow_strength
    aug_params: dict[str, float]       # exposure, gamma_jitter, motion_px, motion_rad, occluder_prob, bg_style

def sample_params_v2(rng, index, shape_dim, expr_dim, joint_count, config) -> SampleParamsV2
```
v1 alanları v1 ile aynı dağılımdan, aynı sırayla çekilir; ardından v2 alanları. Kamera eye/target v2'de pitch/yaw alanlarından
yeniden hesaplanır (pitch < 0 = kamera yüzün altında, bazal).

### `texture.py`
```python
@dataclass(frozen=True)
class HairTexture:
    albedo_linear: np.ndarray          # (H, W, 3) float32 [0, 1]
    alpha: np.ndarray                  # (H, W) float32 [0, 1]
    roughness: np.ndarray              # (H, W) float32 [0.2, 0.9]

def eye_uv_centers_from_asset(asset) -> tuple[tuple[float, float], tuple[float, float]] | None
def generate_eyebrow_uv_mask(tex_size: int, brow_params: dict[str, float], eye_uv_centers: tuple | None = None) -> np.ndarray  # bool
def apply_brows(tex: ProceduralTexture, brow_mask: np.ndarray, rng, brow_params, *, eye_uv_centers: tuple | None = None) -> ProceduralTexture
def apply_anatomical_skin_v2(tex: ProceduralTexture, asset, rng) -> ProceduralTexture
def generate_hair_texture(rng, tex_size=512, params=None) -> HairTexture
```
`eye_uv_centers_from_asset` topolojideki `right_eye`/`left_eye` bölgelerinden UV göz merkezlerini çıkarır.
`apply_anatomical_skin_v2` dudak tonu, göz sklera/irisi ve alt yüz sakal dokusu ekler.

### `accessories.py`
```python
def build_hair_shell(asset, face_mesh, rng, params) -> SceneMesh | None     # scalp (+ face üst bandı) bölgesinden normal yönünde ofset
def build_glasses_meshes(asset, face_mesh, rng, params) -> list[SceneMesh]  # göz referanslarına göre halka çerçeve + köprü + saplar + cam diski
def build_hat_mesh(asset, face_mesh, rng, params) -> SceneMesh | None
def build_clothing_mesh(face_mesh, rng) -> SceneMesh | None                 # boyun bölgesi altında yaka/omuz
def assemble_scene(asset, face_mesh, rng, params: SampleParamsV2) -> list[SceneMesh]   # ilk eleman yüz
```

### `lighting.py`
```python
@dataclass(frozen=True)
class PointAreaLight: position_world: np.ndarray; color_rgb: np.ndarray; radius_m: float
@dataclass(frozen=True)
class FlashLight: enabled: bool; intensity: float; color_rgb: np.ndarray; beam_cos_exp: float
@dataclass(frozen=True)
class LightingRig: env: EnvLighting; lights: tuple[PointAreaLight, ...]; flash: FlashLight

def sample_lighting_rig(rng, cam_position_world, cam_forward_world, env=None, light_params=None) -> LightingRig
def shade_surface(pts_world, normals_world, view_dir, albedo, roughness, rig, shadow_vis=None) -> np.ndarray  # (...,3) >= 0
```
`shadow_vis`: ışık başına (..., L) görünürlük [0,1]; None = tam görünür.

### `augment.py`
```python
def generate_background(rng, height, width, style: int) -> np.ndarray                 # (H, W, 3) float32 linear
def apply_color_exposure(rgb_linear, exposure: float, gamma_jitter: float) -> np.ndarray
def apply_motion_blur(rgb_linear, length_px: float, angle_rad: float) -> np.ndarray     # enerji korur
def apply_partial_occluder(rng, rgb_linear) -> tuple[np.ndarray, np.ndarray]            # (rgb, occluder_mask bool)
```

### `raster.py`
```python
@dataclass(frozen=True)
class SceneBuffers:
    # v1 RasterBuffers alanları (yalnız GÖRÜNÜR yüz pikseli için): mask, depth, cam_normal, uv, region_id, face_id
    mask: np.ndarray; depth: np.ndarray; cam_normal: np.ndarray; uv: np.ndarray; region_id: np.ndarray; face_id: np.ndarray
    seg_id: np.ndarray                 # (H, W) uint8
    face_raw_mask: np.ndarray          # (H, W) bool, aksesuarsız yüz kapsamı
    mesh_index: np.ndarray             # (H, W) int16, -1 arka plan
    scene_depth: np.ndarray            # (H, W) float32, en yakın opak yüzey
    scene_normal: np.ndarray           # (H, W, 3) float32 kamera uzayı (gölgelendirme için)
    scene_uv: np.ndarray               # (H, W, 2) float32 (ağın kendi UV'si)
    lens_alpha: np.ndarray             # (H, W) float32 (0 = cam yok)

def rasterize_scene(meshes: list[SceneMesh], cam, alpha_textures: dict[str, np.ndarray] | None = None, near=0.05, region_names: tuple[str, ...] | None = None) -> SceneBuffers
def shadow_visibility(meshes, light_pos_world, pts_world, size=128) -> np.ndarray   # (N,) [0,1], derinlik haritası testi
```
Opak ağlar z-buffer'a yazar; alfa dokulu ağlarda (saç) `alpha < 0.35` pikseller atlanır; cam (`alpha < 1`) ayrı katman.
`lens_alpha <= 0.5` → yüz etiketleri camın arkasında geçerli kalır; `> 0.5` → örtülmüş sayılır.

### `labels.py`
```python
@dataclass(frozen=True)
class RenderedSampleV2:
    # RenderedSample alanları + seg (H,W) uint8 0..10, occlusion (H,W) uint8 {0,1}
def render_and_label_v2(scene, cam, skin_tex, hair_tex, rig, params, rng, *, region_names: tuple[str, ...], eyebrow_mask: np.ndarray | None = None, ref_points_world: Mapping[str, np.ndarray] | None = None, eye_uv_centers: tuple | None = None) -> RenderedSampleV2
```
`occlusion = face_raw_mask & ~face_visible` (bozulma ve 2B örtücü sonrası). Landmark görünürlüğü tam sahne derinliği ve
2B örtücüye karşı sınanır. Radyal bozulmada kadraj dışı köşeler RGB için `border_mode="nearest"` ile prosedürel arka plan
dolgusu alırken geometri ve etiket haritaları 0 kalır. `seg` yüz pikselleri: nose→2, lips→3, left/right_eye→4, kaş maskesi→5,
ear (topolojide varsa)→7, diğer→1.

### `pipeline.py`
`SynthConfig` yeni alanlar: `version: int = 1`, `workers: int = 1`, `shard_size: int = 1000`.
`version == 2` → `sample_params_v2` + `assemble_scene` + `render_and_label_v2`, generator `"nasoframe.gor5.synth.v2"`.
`generate_dataset(store, config, resume_dir=None)` / CLI `--resume-dir`: tamamlanmış shard'ları `shard_manifest.json` ve
`sXXXX.jsonl` üzerinden doğrulayıp atlar, eksik shard'ları tamamlar.

## 3. Veri seti düzeni (v2)

```text
<store>/<version>/
  manifest.json          # schema_version 2, generator, seed, sample_count, splits, shard_size,
                         # shards [{shard_id, path, sample_count, sha256 (shard_manifest), bytes}], seg_classes,
                         # model, image_size, config, samples_sha256, version
  samples.jsonl          # örnek sırasıyla; paths.rgb = "shards/s0000/synthetic-000000/rgb.jpg"
  shards/s0000/shard_manifest.json   # shard dosyalarının path/sha256/bytes listesi
  shards/s0000/synthetic-000000/{rgb.jpg, labels.npz}
```
`samples.jsonl` v1 alanlarına ek: `params.pitch_deg`, `params.yaw_deg`, `params.blur_sigma_px`, `params.exposure_gain`,
`accessories` (hangi aksesuarlar), `lighting.lights`, `lighting.flash`, `lighting.params`, `augment`.
`sample_id` v2'de 6 hane (`synthetic-000000`).

## 4. Çok işlemli üretim ve determinizm

`rng = sample_generator(seed, index)`; tüm alt akışlar bundan türetilir. `ProcessPoolExecutor(workers)` shard başına görev;
`workers` çıktıyı değiştirmez. Ana süreç shard sırasıyla birleştirir, manifestleri yazar, atomik rename.
Hedef: 16 çekirdekte 256×256 için 100 bin görüntü ≈ 0,3–0,6 saat (tahmin; gerçek ölçüm README'ye).

## 5. Sıra

Faz 1 (paralel): P0 → hemen ardından P1, P2, P3, P4, P5, P6. Faz 2: P7. Faz 3: P8.

## 6. Kabul testleri (`ml/synth/tests/`, CPU, hızlı)

| Paket | Test |
|---|---|
| P0 | `face_scene_mesh` alanları ve şekilleri; SEG_CLASSES 11 eleman |
| P1 | 1000 örnekte pitch ∈ [-50, 25] ve bazal oranı %25 ± %5; determinizm; `sample_params` (v1) çıktısı değişmedi |
| P2 | Kaş maskesi bool ve sonlu; saç alfa [0,1]; v1 `generate_skin_texture` çıktısı değişmedi |
| P3 | Sentetik/tiny42 yüzünde saç/gözlük/şapka/kıyafet: sonlu köşe, birim normal, geçerli indeks; gözlük göz önünde (+Z) |
| P4 | Flaş kamera konumunda; çıktı sonlu ve ≥ 0; gölgede parlaklık azalır |
| P5 | Hareket bulanıklığı enerji korur; örtücü maskesi bool; sonluluk |
| P6 | Yüzün önündeki opak ağ yüzü örter (mask=0, seg_id=aksesuar, face_raw_mask=1); v1 `rasterize_mesh` değişmedi |
| P7 | Örtülen pikselde mask=0, cam_normal=0, uv=0, occlusion=1; mask==1'de normal normu 1 ± 1e-4 |
| P8 | workers=1 ve workers=4 aynı sürüm ve bayt-birebir dosyalar; v1 yapılandırması eski sürüm özetini korur; synth_dataset v2'yi okur |

## 7. Kararlar

1. Pitch < 0 = kamera yüzün altında (v1 `sampling.py` ile uyumlu); bazal sınıfı `pitch <= -18`.
2. Kulak: topolojide `left_ear`/`right_ear` varsa kullanılır; yoksa `ear` sınıfı boş kalır (v2'de tahmini seçici yok).
3. Cam: `lens_alpha <= 0.5` → yüz etiketleri geçerli, seg=8; `> 0.5` → örtülmüş, seg=8.
4. Dosya listesi shard manifestlerinde; kök manifest shard özetlerini tutar.
5. `seg` 0..9 M2 sınıfları, 10 = occluder (M2 eğitiminde ignore).
