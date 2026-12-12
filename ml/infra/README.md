# GOR-3 ML altyapısı

Yerel MLflow sunucusu koşu bilgilerini SQLite’a, koşu çıktılarını da aynı durum dizinindeki `artifacts/` klasörüne kaydeder. İstemci her ikisine HTTP üzerinden erişir. Sunucu yalnız `127.0.0.1` üzerinde dinler.

## Yerel kurulum

Komutları repo kökünden çalıştırın. Bu örnek, sistem Python’unda çalışır durumda bir CUDA PyTorch kurulumu kullanır. `--system-site-packages` sanal ortamın mevcut PyTorch kurulumuna erişmesini sağlar. MLflow kendi sanal ortamına kurulur.

```powershell
python -m venv --system-site-packages data/gor3/venv
$Python = 'data/gor3/venv/Scripts/python.exe'
& $Python -m pip install -r ml/infra/requirements-tracking.txt
& $Python -m ml.infra.tracking --state-dir data/gor3/tracking --port 5000
```

Linux’ta sanal ortam yorumlayıcısının yolu `data/gor3/venv/bin/python`. Sunucuyu çalıştıran terminal açıkken MLflow arayüzü `http://127.0.0.1:5000` adresindedir. Aynı durum diziniyle yeniden başlatıldığında eski koşular erişilebilir.

## Veri sürümü ve CUDA denemesi

İkinci bir PowerShell terminalinde sentetik veri sürümünü üretin ve koşuyu başlatın.

```powershell
$Python = 'data/gor3/venv/Scripts/python.exe'
$Snapshot = & $Python -m ml.infra.dataset --store data/gor3/datasets --seed 42 --samples 128
& $Python -m ml.infra.gpu_smoke --snapshot $Snapshot --tracking-uri http://127.0.0.1:5000
```

Veri sürümü içerik özetiyle adlandırılır. Manifest, örnek sayısını, eğitim ve doğrulama ayrımını, üretim tohumunu ve veri dosyasının özetini kaydeder. Örneklerde kaynak ve rıza referansı bulunur. Bu üreteç yalnız sentetik sayısal veri oluşturduğu için rıza referansı boştur.

Koşu komutu yalnız üreteçle yeniden doğrulanabilen bu veri sürümlerini kabul eder. Varsayılan cihaz CUDA’dır. CUDA kullanılamazsa komut hata verir. `--device cpu` izleme hattını geliştirme makinesinde denemek için seçilebilir.

Sentetik üreteç 20–10000 örnek kabul eder; her ayrımda en az dört örnek bulunur. Seed 42 ve 128 örnek için sürüm özeti `ebbfd6e5dc67fa9f922762662e3c76f1fcbec956c6f812852852113f3733633c` olarak korunur.

Başarılı koşunun JSON çıktısında `run_id`, `dataset_version`, `actual_device`, eğitim öncesi/sonrası doğrulama MSE’si, `git_commit`, `torch_version`, `cuda_version` ve `compute_target` yer alır. Komut, bitmiş koşuyu MLflow’dan tekrar okur ve parametreleri, metrikleri, `manifest.json` ile `smoke-result.json` çıktılarını karşılaştırır. Deneme kapsamında MLflow’a bu iki sentetik JSON yazılır.

2026-12-12 tarihinde yerel RTX 5070 (`cuda:0`) üzerinde doğrulanan koşuda veri sürümü `ebbfd6e5dc67fa9f922762662e3c76f1fcbec956c6f812852852113f3733633c` idi. Doğrulama MSE’si `1,0396` değerinden `0,00039` değerine indi. Bulut GPU koşusu henüz yapılmadı; bulut hesabı gerekiyor.

## Tek bulut GPU ile aynı deneme

Erişimi önceden kurulmuş bir GPU makinesinde repo, uyumlu CUDA PyTorch ve izleme bağımlılıkları gerekir. Sürümü uzak makinede aynı tohum ve örnek sayısıyla yeniden üretebilirsiniz. MLflow makinesinden GPU makinesine aşağıdaki gibi bir SSH ters tüneli açıldığında koşu aynı yerel HTTP adresini kullanır.

```bash
ssh -N -T -o ExitOnForwardFailure=yes -R 127.0.0.1:5000:127.0.0.1:5000 gpu-host
```

`gpu-host` yapılandırılmış SSH hedefidir. Uzak SSH sunucusunda `GatewayPorts` kapalı olmalıdır. Tünel açıldıktan sonra GPU makinesindeki dinleyicinin yalnız `127.0.0.1:5000` üzerinde olduğunu doğrulayın.

GPU makinesinde aynı sentetik snapshot’ı üretip koşuyu çalıştırın. `--compute-target` ile hedefi etiketleyin; örneğin:

```bash
SNAPSHOT=$(python -m ml.infra.dataset --store data/gor3/datasets --seed 42 --samples 128)
python -m ml.infra.gpu_smoke --snapshot "$SNAPSHOT" --tracking-uri http://127.0.0.1:5000 --compute-target cloud-gpu
```

JSON çıktısındaki `actual_device`, `gpu_name`, `git_commit`, `torch_version`, `cuda_version` ve `run_id` değerlerini kaydedin. `run_id` MLflow sunucusunda doğrulanır.

## Gerçek ve harici veri sürümleme

Gerçek veri dosyalarını Git’e veya MLflow artifact’lerine koymayın. Veriyi repo dışında, erişimi kısıtlı ve onaylı bir depoda tutun. `create_snapshot` kaynak dosyaları snapshot deposuna kopyalar; deposu da repo dışında olmalıdır. Örnek API çağrısı aşağıdaki bölümde sahte yollar ve kimliklerle verilmiştir.

Genel snapshot `manifest.json` içinde `schema_version`, `generator`, `sample_count`, `splits`, `samples_sha256`, `extra` ve `version` alanları bulunur. `samples.jsonl` satırları `sample_id`, `split`, `source`, `consent_ref`, `person_id` ve dosya kayıtlarını (`path`, `sha256`, `bytes`) taşır. Her kişi tek bir ayrımda bulunmalıdır. Gerçek/harici kaynaklarda boş olmayan `consent_ref` zorunludur; referansın geçerliliği çağıran tarafından doğrulanır.

`load_snapshot(snapshot)` manifest sürüm özetini, kanonik JSONL’yi, örnek ve ayrım sayılarını, kişi/izin kurallarını, dosya özetlerini ve dizin envanterini doğrular. Doğrulanmış `SnapshotInfo` nesnesi `snapshot`, `manifest`, `samples` ve `version` alanlarını sunar.

## Gizlilik sınırları

Tracking URI yalnız HTTP(S) sunucu kökü olabilir. Varsayılan izinli host `127.0.0.1`’dir. Dahili HTTPS sunucusu kullanırken host adını `NASOFRAME_MLFLOW_ALLOWED_HOSTS` değişkenine virgülle ayrılmış olarak ekleyin; örneğin `NASOFRAME_MLFLOW_ALLOWED_HOSTS=mlflow.internal.example`. URI’ye kimlik bilgisi, yol, sorgu veya fragment eklenemez.

MLflow oturumları telemetriyi kapatır, devralınan etkin koşu seçimlerini temizler ve izinli host’ları `NO_PROXY`/`no_proxy` içine ekleyerek proxy’den çıkarır. `tracking.py` sunucuyu başlatırken devralınan `MLFLOW_*` değişkenlerini temizler ve telemetriyi kapatır. Artifact’ler sunucu üzerinden aktarılmalıdır. Ham görüntü uzantılı dosyaların (`jpg`, `jpeg`, `png`, `bmp`, `webp`, `heic`, `tif`, `tiff`, `exr`, `hdr`) MLflow’a yüklenmesi `guard_artifact` tarafından engellenir.

## Kendi sunucumuzda dağıtım

Sunucuyu `127.0.0.1` üzerinde bırakın ve dış erişimi TLS sonlandıran ters vekil üzerinden verin. MLflow portunu ağa doğrudan açmayın. Basic authentication için sunucuyu `--auth` ile başlatın; bu seçenek MLflow’un `basic-auth` uygulamasını etkinleştirir.

```powershell
& $Python -m ml.infra.tracking --state-dir data/gor3/tracking --port 5000 --auth
```

`tracking.db` (backend ve registry store) ile `artifacts/` dizinini birlikte ve düzenli yedekleyin. TLS’li ters vekilin kullandığı dahili HTTPS host’unu istemcide `NASOFRAME_MLFLOW_ALLOWED_HOSTS` ile izin listesine ekleyin.

## Genel veri snapshot API’si

`create_snapshot(store, source_dir, records, *, generator, extra=None)` yetkili kaynak dizinindeki dosyaları içerik adresli bir sürüme kopyalar. Gerçek veriyi repo dışında, onaylı depolamada tutun. Aşağıdaki kimlikler yalnız kullanım örneğidir:

```python
from pathlib import Path
from ml.infra.dataset import SampleRecord, create_snapshot, load_snapshot

snapshot = create_snapshot(
    Path("approved_snapshot_store"),
    Path("approved_source"),
    [SampleRecord(
        sample_id="anonymous-example",
        split="train",
        files=("capture/example.bin",),
        source="volunteer",
        consent_ref="consent-register:example",
        person_id="anonymous-person-example",
    )],
    generator="approved-import.v1",
    extra={"inventory_revision": 1},
)
info = load_snapshot(snapshot)
print(info.version, info.manifest["sample_count"])
```

`SampleRecord` ayrımları `train`, `validation`, `test`, `reference` olabilir. `files` yolları kaynak dizinine göreli, `/` ayraçlı yollardır. Mutlak yollar, `..`, symlink ve junction kabul edilmez. `source != "synthetic"` için boş olmayan `consent_ref` zorunludur; bu alan izin belgesinin referansıdır, belgenin geçerliliğini doğrulamak çağıranın sorumluluğudur. Aynı `person_id` birden fazla ayrımda yer alamaz; `sample_id` benzersiz olmalıdır.

Sürüm dizini `<store>/<version>/` altında `files/`, kanonik `samples.jsonl` ve `manifest.json` içerir. Her örnek kaynak, rıza ve kişi referanslarıyla birlikte dosyaların göreli yolunu, SHA-256 özetini ve bayt sayısını taşır. Küçük manifest; şema sürümünü, üreteci, örnek/ayrım sayılarını, JSONL özetini ve `extra` bilgisini içerir. Sürüm, `version` alanı hariç kanonik manifestin SHA-256 özetidir; kayıt/dosya sırası ve kaynak dizininin konumu sürümü etkilemez. Manifest sınırı 64 KiB, tek örnek satırı sınırı 1 MiB’dir; toplam örnek dizini manifest sınırına dahil değildir.

Yayın aynı depoda geçici dizin ve atomik yeniden adlandırmayla yapılır. Aynı sürüm varsa yeniden kullanılmadan önce doğrulanır. `load_snapshot` bir `SnapshotInfo` (`snapshot`, `manifest`, `samples`, `version`) döndürür; manifesti, örnek dizinini, rıza/kişi kurallarını ve bütün dosya özetlerini doğrular. Bozulma ve izlenmeyen dosyalar `ValueError` üretir; `.` ve `..` içeren geçerli snapshot yolları kabul edilir. Okumalar açılmış dosya tanımlayıcısında düzenli dosya kontrolü ve destekleniyorsa `O_NOFOLLOW` kullanır. POSIX’te yeni dizinler `0700`, dosyalar `0600` izinleriyle oluşturulur; Windows’ta POSIX izinleri uygulanmaz.

Bu genel biçim sentetik smoke biçiminden ayrıdır. `generate_snapshot` / `load_smoke_snapshot` API’si ve GPU denemesinin veri biçimi korunur.
