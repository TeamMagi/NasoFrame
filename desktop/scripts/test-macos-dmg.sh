#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 1 || ! -f "$1" ]]; then
    echo 'Sınama için bir DMG dosyası gerekli.' >&2
    exit 1
fi

workdir=$(mktemp -d "${RUNNER_TEMP:?}/nasoframe-install.XXXXXX")
mount_dir="$workdir/dmg"
app="$workdir/Applications/NasoFrame.app"
app_log="$workdir/nasoframe.log"
app_pid=
mounted=false

cleanup() {
    local status=$?
    if [[ -n "$app_pid" ]]; then
        kill "$app_pid" 2>/dev/null || true
        wait "$app_pid" 2>/dev/null || true
    fi
    if [[ "$mounted" == true ]]; then
        hdiutil detach "$mount_dir" || true
    fi
    if (( status != 0 )) && [[ -f "$app_log" ]]; then
        tail -n 40 "$app_log" >&2
    fi
}
trap cleanup EXIT

mkdir -p "$mount_dir" "$workdir/Applications"
hdiutil attach -readonly -nobrowse -mountpoint "$mount_dir" "$1"
mounted=true
ditto "$mount_dir/NasoFrame.app" "$app"
hdiutil detach "$mount_dir"
mounted=false

ort_dir="$app/Contents/Resources/onnxruntime"
for file in libonnxruntime.dylib LICENSE ThirdPartyNotices.txt; do
    if [[ ! -f "$ort_dir/$file" ]]; then
        echo "Kurulan pakette dosya eksik ($file)." >&2
        exit 1
    fi
done

executable=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$app/Contents/Info.plist")
"$app/Contents/MacOS/$executable" >"$app_log" 2>&1 &
app_pid=$!

deadline=$((SECONDS + 45))
while (( SECONDS < deadline )); do
    if ! kill -0 "$app_pid" 2>/dev/null; then
        echo 'NasoFrame açılışta kapandı.' >&2
        exit 1
    fi
    while IFS= read -r listener; do
        [[ "$listener" == n127.0.0.1:* ]] || continue
        port=${listener##*:}
        if status=$(curl --noproxy '*' --silent --max-time 2 --output /dev/null \
            --write-out '%{http_code}' "http://127.0.0.1:$port/v1/health") && [[ "$status" == 401 ]]; then
            sleep 2
            if ! kill -0 "$app_pid" 2>/dev/null; then
                echo 'NasoFrame API açıldıktan sonra kapandı.' >&2
                exit 1
            fi
            echo 'macOS DMG ilk kurulumu, paketlenen ONNX Runtime ve uygulama açılışı doğrulandı.'
            exit 0
        fi
    done < <(lsof -nP -a -p "$app_pid" -iTCP -sTCP:LISTEN -Fn)
    sleep 0.5
done

echo 'Kurulan uygulamanın loopback API yanıtı alınamadı.' >&2
exit 1
