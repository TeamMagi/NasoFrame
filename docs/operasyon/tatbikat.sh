#!/usr/bin/env bash
# SAM-18 isletim kilavuzu tatbikati (docs/operasyon/model-koruma-uretim.md).
#
# Kilavuzdaki komutlari gecici dizinde, ATILACAK anahtarlarla bastan sona calistirir:
# anahtar uretimi ve izinleri, sifreli paket uretimi, KEK dogrulama ve dondurme, serve.
# Uretim anahtari veya uretim veritabani KULLANMAZ; gecici dizin sonda silinir.
#
# Kullanim (Linux/macOS/WSL; ikililer once derlenmis olmali):
#   cargo build -p naso-license-server --bins
#   NASO_BIN_DIR=target/debug bash docs/operasyon/tatbikat.sh
# Basarida son satir "TATBIKAT TAMAM" olur. Surum degisikliklerinden sonra komutlarin
# kilavuzla hala uyustugunu denemek icin kullanilir.
set -euo pipefail

BIN="${NASO_BIN_DIR:-target/debug}"
LS="$BIN/naso-license-server"
PACK="$BIN/naso-model-pack"
for b in "$LS" "$PACK"; do
  [ -x "$b" ] || { echo "IKILI YOK: $b (NASO_BIN_DIR ayarlayin)"; exit 2; }
done
T="$(mktemp -d "${TMPDIR:-/tmp}/naso-tatbikat.XXXXXX")"
trap 'rm -rf "$T"' EXIT
GIZLI="$T/gizli"; VERI="$T/veri"; YAYIN="$T/yayin"
mkdir -p "$GIZLI" "$VERI" "$YAYIN/drill_model"
umask 077
step() { echo "== $*"; }

step "1 anahtar uretimi ve izinler"
"$LS" keygen --signing-key "$GIZLI/license-signing.key" > "$T/lic.pub"
"$LS" keygen --signing-key "$GIZLI/model-signing.key" > "$T/model.pub"
"$LS" keygen-kek --kek-file "$GIZLI/model-kek.key" > "$T/kek.out"
# keygen-kek yalniz kisa bir ileti yazar; anahtar (onaltilik karakterler) yazmaz.
if grep -Eq '[0-9a-fA-F]{32}' "$T/kek.out"; then
  echo "HATA: keygen-kek anahtar benzeri cikti yazdirdi"; exit 1
fi
for f in license-signing.key model-signing.key model-kek.key; do
  m="$(stat -c %a "$GIZLI/$f" 2>/dev/null || stat -f %Lp "$GIZLI/$f")"
  [ "$m" = "600" ] || { echo "IZIN HATASI $f $m"; exit 1; }
done
[ "$(cat "$T/lic.pub")" != "$(cat "$T/model.pub")" ] || { echo "HATA: iki imza anahtari ayni"; exit 1; }
# Mevcut dosyanin uzerine yazilmaz.
if "$LS" keygen-kek --kek-file "$GIZLI/model-kek.key" 2>/dev/null; then
  echo "HATA: KEK uzerine yazildi"; exit 1
fi

step "2 paket uretimi"
cat > "$T/meta.json" <<'JSON'
{"schema_version":1,"name":"drill_model","version":"1.0.0",
 "file":{"path":"drill_model.onnx","sha256":"","size_bytes":0},
 "inputs":[],"outputs":[],
 "preprocess":{"width":1,"height":1,"color":"rgb","layout":"nchw","pixel_scale":1.0,"mean":[0.0,0.0,0.0],"std":[1.0,1.0,1.0]},
 "license":{"code":"proprietary","weights":"proprietary","training_data":"owned","attribution":null},"encrypted":false}
JSON
echo '{"models":["drill_model"]}' > "$GIZLI/owned-models.json"
head -c 8192 /dev/urandom > "$T/model.onnx"
"$PACK" --manifest "$T/meta.json" --input "$T/model.onnx" --output "$YAYIN/drill_model/1.0.0" \
  --db "$VERI/licenses.sqlite" --kek-file "$GIZLI/model-kek.key" \
  --signing-key "$GIZLI/model-signing.key" --owned-models "$GIZLI/owned-models.json" \
  --confirm-owned-model
for f in manifest.json manifest.sig drill_model.onnx; do
  [ -f "$YAYIN/drill_model/1.0.0/$f" ] || { echo "EKSIK DOSYA $f"; exit 1; }
done
[ "$(head -c 8 "$YAYIN/drill_model/1.0.0/drill_model.onnx")" = "NASOMPK1" ] \
  || { echo "HATA: yuk sifreli zarf degil"; exit 1; }
if cmp -s "$T/model.onnx" "$YAYIN/drill_model/1.0.0/drill_model.onnx"; then
  echo "HATA: model duz yazildi"; exit 1
fi
grep -q '"encrypted": true' "$YAYIN/drill_model/1.0.0/manifest.json" \
  || { echo "HATA: manifest encrypted:true degil"; exit 1; }

step "2b ayni ad+surum ikinci kez kaydedilemez; ust dizin yoksa hata"
if "$PACK" --manifest "$T/meta.json" --input "$T/model.onnx" --output "$YAYIN/drill_model/1.0.0-b" \
  --db "$VERI/licenses.sqlite" --kek-file "$GIZLI/model-kek.key" \
  --signing-key "$GIZLI/model-signing.key" --owned-models "$GIZLI/owned-models.json" \
  --confirm-owned-model 2>/dev/null; then
  echo "HATA: ayni ad+surum ikinci kez paketlendi"; exit 1
fi
[ ! -e "$YAYIN/drill_model/1.0.0-b" ] || { echo "HATA: basarisiz paket yayimlandi"; exit 1; }
if "$PACK" --manifest "$T/meta.json" --input "$T/model.onnx" --output "$YAYIN/yok/1.0.1" \
  --db "$VERI/licenses.sqlite" --kek-file "$GIZLI/model-kek.key" \
  --signing-key "$GIZLI/model-signing.key" --owned-models "$GIZLI/owned-models.json" \
  --confirm-owned-model 2>/dev/null; then
  echo "HATA: ust dizin yokken paketlendi"; exit 1
fi

step "3 KEK dogrulama"
"$LS" verify-kek --db "$VERI/licenses.sqlite" --kek-file "$GIZLI/model-kek.key"

step "4 KEK dondurme"
"$LS" keygen-kek --kek-file "$GIZLI/model-kek-yeni.key"
cp "$VERI/licenses.sqlite" "$T/yedek.sqlite"
"$LS" rewrap-kek --db "$VERI/licenses.sqlite" \
  --old-kek-file "$GIZLI/model-kek.key" --new-kek-file "$GIZLI/model-kek-yeni.key"
"$LS" verify-kek --db "$VERI/licenses.sqlite" --kek-file "$GIZLI/model-kek-yeni.key"
if "$LS" verify-kek --db "$VERI/licenses.sqlite" --kek-file "$GIZLI/model-kek.key" 2>/dev/null; then
  echo "HATA: eski KEK hala aciyor"; exit 1
fi
# Dondurmeden onceki veritabani yedegi eski KEK ile hala acilir (kurtarma senaryosu).
"$LS" verify-kek --db "$T/yedek.sqlite" --kek-file "$GIZLI/model-kek.key"

step "5 serve yeni KEK dosyasini kabul eder"
PORT=$((20000 + RANDOM % 20000))
"$LS" serve --db "$VERI/licenses.sqlite" --signing-key "$GIZLI/license-signing.key" \
  --model-kek-file "$GIZLI/model-kek-yeni.key" --listen "127.0.0.1:$PORT" > "$T/serve.log" 2>&1 &
PID=$!
sleep 2
if ! kill -0 "$PID" 2>/dev/null; then
  echo "HATA: serve basladiktan sonra kapandi"; cat "$T/serve.log"; exit 1
fi
kill "$PID"; wait "$PID" 2>/dev/null || true

echo "TATBIKAT TAMAM"
