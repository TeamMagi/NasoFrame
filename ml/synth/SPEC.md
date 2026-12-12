# GOR-4 — Sentetik veri hattı v1 (`ml/synth/`) teknik spesifikasyonu

Kaynak sözleşmeler: `ml/facemodel/nfm.py`, `ml/facemodel/lbs.py`, `ml/infra/dataset.py`, `ml/train/m1.py`,
`crates/facemodel/src/topology/file.rs`, `crates/render/src/camera.rs`.

Bağımlılıklar: Python 3.11 stdlib, `numpy`, `scipy`, `Pillow`. Yeni bağımlılık yok. Blender yok; CPU numpy rasterizer.
FLAME doku uzayı kullanılmaz; doku prosedüreldir. Gerçek yüz verisi kullanılmaz.

Geliştirme girdisi (Git dışı): `data/synth-model/tiny42.nfm` + `data/synth-model/tiny42.topology.json`
(`cargo run -p naso-facemodel --example write_synthetic|write_topology`). Gerçek FLAME 2023 Open gelince yalnız yollar değişir.
Testler bu dosyalara bağlı kalmaz: test içinde küçük sentetik `.nfm` (`ml.facemodel.nfm.write_nfm`) ve topoloji JSON üretilir
ya da `crates/facemodel/tests/fixtures/tiny42.nfm` kullanılır.

## Koordinat sözleşmeleri

- **Dünya:** `+X` kişinin solu, `+Y` yukarı, `+Z` ileri; birim metre (ADR 0002).
- **Kamera (OpenCV):** `+x` sağ, `+y` aşağı, `+z` ileri (sahneye doğru). Piksel `(col,row)` merkezi `(col+0.5,row+0.5)`.
- **Kamera uzayı birim normal:** kameraya bakan yüzeyde `n_z < 0` (`m1.py` ile uyumlu).

## 1. Modüller

| Dosya | Sorumluluk |
|---|---|
| `__init__.py` | Dışa aktarımlar (`SynthConfig`, `generate_dataset`, `verify_dataset`) |
| `model.py` | `.nfm` + topoloji JSON yükleme/doğrulama (FNV-1a 64 `template_hash`, eksen, UV bölmesi, bölgeler, referans köşeler); LBS sarmalayıcı (`ml/facemodel/lbs.py`); UV-bölünmüş ağ ve köşe normalleri |
| `sampling.py` | Örnek başına deterministik PCG64 akışı; şekil/ifade/poz/öteleme, burun bölgesel çeşitliliği, kamera, telefon optiği/sensör, ışık parametreleri |
| `texture.py` | UV uzayında prosedürel cilt: ten tonu, çok ölçekli gözenek, çil/leke, bölgesel kızarıklık, pürüzlülük |
| `lighting.py` | Prosedürel L2 küresel harmonik (9×RGB) ortam ışığı + isteğe bağlı Radiance `.hdr` (RGBE) okuyucu ve equirect → SH |
| `camera.py` | Pinhole kamera (`camera.rs` ile uyumlu), 24–77 mm eşdeğeri odak, radyal bozulma, telefon ISP (beyaz dengesi, bulanıklık, gürültü, JPEG) |
| `raster.py` | NumPy z-buffer rasterizer: arka yüz eleme, perspektif-düzeltmeli barisentrik ara değerleme |
| `labels.py` | Gölgelendirme + ISP + etiket paketi (normal, UV, derinlik, maske, bölge, 2B landmark) |
| `pipeline.py` | `SynthConfig`, içerik özetli sürüm, atomik yayın, `verify_dataset`, isteğe bağlı `NASOM1V1` dışa aktarma, CLI |

## 2. Genel API

### `model.py`
```python
@dataclass(frozen=True)
class FaceAsset:
    nfm: NfmModel
    vertex_count: int                    # N
    face_count: int                      # F
    split_vertex_count: int              # M >= N
    template_hash: str                   # 16 hex, FNV-1a 64 (file.rs ile aynı tanım)
    source_vertex: np.ndarray            # (M,) int32
    split_uv: np.ndarray                 # (M, 2) float64, [0, 1]
    split_faces: np.ndarray              # (F, 3) int32, 0..M-1
    region_names: tuple[str, ...]        # topolojideki bölge adları, alfabetik; ID = index + 1 (0 = arka plan)
    vertex_region_id: np.ndarray         # (N,) uint8; çakışmada öncelik: nose > lips > *eye > face > diğerleri
    reference_vertices: dict[str, int]   # topolojideki TÜM referans köşeler (ad -> 0..N-1)

@dataclass(frozen=True)
class EvaluatedMesh:
    vertices_world: np.ndarray           # (M, 3) float64, m
    normals_world: np.ndarray            # (M, 3) float64, birim, alan ağırlıklı (bölünmüş köşeler kaynak köşenin normalini paylaşır)
    uv: np.ndarray                       # (M, 2) float64
    faces: np.ndarray                    # (F, 3) int32
    region_ids: np.ndarray               # (M,) uint8
    ref_points_world: dict[str, np.ndarray]  # ad -> (3,) float64
    joints_world: np.ndarray             # (J, 3) float64

def load_face_asset(nfm_path: Path, topology_path: Path) -> FaceAsset
def evaluate_mesh(asset, shape=None, expression=None, pose=None, translation=None) -> EvaluatedMesh
#   shape (K_s,), expression (K_e,), pose (J,3) eksen-açı rad, translation (3,) m; None = sıfır
```

### `sampling.py`
```python
@dataclass(frozen=True)
class SampleParams:
    sample_id: str                       # "synthetic-00000"
    split: Literal["train", "validation"]
    shape: np.ndarray                    # (K_s,) float32
    expression: np.ndarray               # (K_e,) float32
    pose: np.ndarray                     # (J, 3) float32, rad
    translation: np.ndarray              # (3,) float32, m
    eye_world: np.ndarray                # (3,) float64
    target_world: np.ndarray             # (3,) float64
    up_world: np.ndarray                 # (3,) float64, birim
    focal_eq_mm: float                   # [24, 77]
    distortion_k1_k2: tuple[float, float]  # |k1| <= 0.08
    sensor_noise_sigma: float            # [0.002, 0.02]
    blur_sigma_px: float                 # [0.0, 1.2]
    wb_gains_rgb: tuple[float, float, float]
    jpeg_quality: int                    # [75, 98]
    skin_tone_params: dict[str, float]   # melanin, hemoglobin, pore_amp, freckle_density
    sh_seed: int
    nose_params: dict[str, float]        # bkz. Kararlar 5

def sample_generator(seed: int, index: int) -> np.random.Generator   # sha256(f"{seed}:{index}") -> PCG64
def sample_params(rng, index, shape_dim, expr_dim, joint_count, config: SynthConfig) -> SampleParams
```
Kamera uzaklığı `[0.35, 0.75] m`, hedef yüz merkezi civarı; yaw ±60°, pitch ±25° (profil ve bazal açılar dahil).

### `texture.py`
```python
@dataclass(frozen=True)
class ProceduralTexture:
    albedo_linear: np.ndarray            # (H_t, W_t, 3) float32, [0, 1]
    roughness: np.ndarray                # (H_t, W_t) float32, [0.25, 0.85]

def generate_skin_texture(rng, tex_size: int = 512, params: dict[str, float] | None = None) -> ProceduralTexture
def sample_texture_bilinear(tex, uv) -> tuple[np.ndarray, np.ndarray]   # albedo (...,3), roughness (...)
```

### `lighting.py`
```python
@dataclass(frozen=True)
class EnvLighting:
    sh_coeffs: np.ndarray                # (9, 3) float32
    source: str                          # "procedural-sh" veya dosya adı

def read_hdr_rgbe(path: Path) -> np.ndarray            # (H, W, 3) float32 linear
def envmap_to_sh(env_rgb: np.ndarray) -> np.ndarray    # (9, 3) float32
def sample_procedural_sh(rng) -> EnvLighting
def eval_sh_irradiance(normals_world, sh_coeffs) -> np.ndarray   # (..., 3) float32, >= 0
```

### `camera.py`
```python
@dataclass(frozen=True)
class PhoneCamera:
    fx: float; fy: float; cx: float; cy: float
    width: int; height: int
    rotation: np.ndarray                 # (3,3) dünya -> kamera, det = +1
    translation: np.ndarray              # (3,) m
    k1: float; k2: float
    focal_eq_mm: float

def build_phone_camera(eye, target, up, width, height, focal_eq_mm, k1=0.0, k2=0.0) -> PhoneCamera
#   f_px = (focal_eq_mm / 36.0) * max(width, height)
def world_to_camera(cam, pts_world) -> np.ndarray
def project_points(cam, pts_world, near=0.05) -> tuple[uv_px, depth, valid]   # bozulma dahil
def distort_image(img, cam, *, nearest: bool = False) -> np.ndarray          # k1=k2=0 iken kimlik
def apply_phone_isp(rgb_linear, rng, wb_gains, blur_sigma, noise_sigma, jpeg_quality) -> np.ndarray  # (H,W,3) uint8 sRGB
```

### `raster.py`
```python
@dataclass(frozen=True)
class RasterBuffers:
    mask: np.ndarray                     # (H, W) bool
    depth: np.ndarray                    # (H, W) float32, m, arka plan 0
    cam_normal: np.ndarray               # (H, W, 3) float32, birim, arka plan 0
    uv: np.ndarray                       # (H, W, 2) float32, arka plan 0
    region_id: np.ndarray                # (H, W) uint8, 0 arka plan
    face_id: np.ndarray                  # (H, W) int32, -1 arka plan

def rasterize_mesh(mesh: EvaluatedMesh, cam: PhoneCamera, near=0.05, cull_backface=True) -> RasterBuffers
```
Rasterizer bozulmasız pinhole ile çizer; bozulma `labels.py`'de tüm haritalara aynı `distort_image` ile uygulanır
(maske/bölge için nearest, diğerleri bilinear + normal yeniden normalize).

### `labels.py`
```python
@dataclass(frozen=True)
class RenderedSample:
    rgb_u8: np.ndarray                   # (H, W, 3) uint8 sRGB
    cam_normal: np.ndarray               # (H, W, 3) float32
    uv: np.ndarray                       # (H, W, 2) float32
    depth: np.ndarray                    # (H, W) float32
    mask: np.ndarray                     # (H, W) uint8 {0,1}
    region_seg: np.ndarray               # (H, W) uint8 0..R
    landmark_names: tuple[str, ...]      # FaceAsset.reference_vertices adları, alfabetik
    landmarks_2d: np.ndarray             # (L, 2) float32 px
    landmarks_visible: np.ndarray        # (L,) bool (görüntü içi + z-buffer testi)

def render_and_label(mesh, cam, texture, lighting, params, rng) -> RenderedSample
```
Arka plan: düz/gradyan prosedürel renk; arka plan pikselleri tüm etiketlerde 0.

### `pipeline.py`
```python
@dataclass(frozen=True)
class SynthConfig:
    nfm_path: Path
    topology_path: Path
    width: int = 256
    height: int = 256
    samples: int = 64
    seed: int = 42
    tex_size: int = 512
    val_modulus: int = 5                 # index % 5 == 0 -> validation
    hdr_paths: tuple[Path, ...] = ()

def generate_dataset(store: Path, config: SynthConfig) -> Path    # <store>/<version>
def verify_dataset(snapshot: Path, config: SynthConfig) -> dict   # fark varsa ValueError
def export_m1_fixture(snapshot: Path, out_path: Path) -> None     # NASOM1V1 (ml/train/README.md biçimi)
```
CLI: `python -m ml.synth.pipeline --nfm ... --topology ... --store data/synth --samples 64 --seed 42 [--hdr x.hdr] [--m1-fixture out.bin]`
— son satırda sürüm yolunu yazdırır.

## 3. Veri seti düzeni

```text
<store>/<version>/
  manifest.json            # kanonik JSON (sort_keys, separators=(",", ":"), sonda \n)
  samples.jsonl            # örnek başına bir kanonik JSON satırı
  frames/synthetic-00000/
    rgb.jpg
    labels.npz             # cam_normal, uv, depth, mask, region_seg; deterministik ZIP (sabit tarih 1980-01-01)
```

`manifest.json`: `schema_version: 1`, `generator: "nasoframe.gor4.synth.v1"`, `seed`, `sample_count`,
`splits {train, validation}`, `model {template_hash, vertex_count, face_count, regions}`, `image_size {width, height}`,
`config` (tex_size, val_modulus, hdr dosyalarının sha256'ları), `files [{path, sha256, bytes}]` (alfabetik),
`version = sha256(manifest_without_version)`. Atomik yayın `ml/infra/dataset.py` kalıbıyla.

`samples.jsonl` satırı: `sample_id`, `split`, `source: "synthetic"`, `consent_ref: null`,
`params {shape, expression, pose, translation}`, `camera {fx, fy, cx, cy, width, height, rotation, translation, k1, k2, focal_eq_mm}`,
`lighting {source, sh_coeffs}`, `landmarks_2d {ad: [x, y, visible]}`, `paths {rgb, labels}`, `sha256 {rgb, labels}`.

## 4. Bağımlılık sırası

1. Paralel: `model.py`, `sampling.py`, `texture.py`, `lighting.py`, `camera.py`
2. `raster.py` (model + camera)
3. `labels.py`
4. `pipeline.py` + `__init__.py`

## 5. Kabul testleri (`ml/synth/tests/`)

| Modül | Test |
|---|---|
| model | Sentetik dosyaları yükler; bozuk `template_hash` → `ValueError`; normaller birim (1e-6); UV [0,1] |
| sampling | Aynı `(seed, index)` bit-birebir aynı; aralıklar sağlanır |
| texture | Sonlu, albedo [0,1], roughness [0.25,0.85]; sınır UV'de NaN yok |
| lighting | Sentetik RGBE baytları okunur; sabit beyaz ortamda yalnız `Y_00` belirgin; irradyans ≥ 0 |
| camera | `R Rᵀ = I`, `det R = 1`; hedefe bakan nokta `z > 0`; `k=0` iken `distort_image` kimlik; ISP `(H,W,3) uint8` |
| raster | İki üçgenli ağda kapsama, z-buffer sırası, normal birim, UV [0,1] |
| labels | Maske {0,1}; ön planda normal birim ve çoğunlukta `n_z < 0`; görünür landmark'lar maske içinde |
| pipeline | Aynı yapılandırma iki kez → aynı sürüm ve bayt-birebir dosyalar; tek bayt bozulmada `verify_dataset` → `ValueError`; NASOM1V1 başlığı doğru |

## 6. Kararlar

1. Bölge çakışması: öncelik `nose > lips > left_eye/right_eye > face > diğerleri`.
2. Bozulma tüm yoğun haritalara aynı haritayla uygulanır; landmark'lar aynı `(k1, k2)` ile projekte edilir.
3. Determinizm: yalnız CPU numpy/Pillow; npz sabit ZIP tarihiyle; JPEG aynı ortamda deterministik.
4. v1'de saç/gözlük/aksesuar yok (GOR-5).
5. Burun çeşitliliği: `SampleParams.nose_params: dict[str, float]` = `{"projection_m": [-0.004, 0.004], "width_scale": [0.9, 1.1]}`.
   `model.apply_nose_variation(asset, mesh, nose_params) -> EvaluatedMesh`: burun bölgesi köşelerini, burun ucu referans köşesine
   uzaklıkla azalan yumuşak ağırlıkla +Z yönünde öteler ve X'te burun merkezine göre ölçekler; normalleri yeniden hesaplar.
   `pipeline.py` bunu `evaluate_mesh` sonrasında çağırır. `nose_tip` referansı yoksa değişiklik yapmaz.
