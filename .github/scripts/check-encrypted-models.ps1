[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Root
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if (-not (Test-Path -LiteralPath $Root)) {
    Write-Output '::warning::Gömülü model dizini yok; modeller üretim hattında yerleştirilir.'
    exit 0
}

$checkedPath = $Root
try {
    $rootPath = (Get-Item -LiteralPath $Root).FullName
    if (-not (Test-Path -LiteralPath $rootPath -PathType Container)) {
        throw 'Model kökü bir dizin olmalıdır.'
    }
    # Yalnız ONNX kaynak kökü denetlenir; FLAME/facemodel deposu bu köke konmaz.
    # Yükleyici ad/sürüm/manifest.json kullanır; ad/manifest.json da desteklenir.
    $files = @(Get-ChildItem -LiteralPath $rootPath -Recurse -File)
    $protectedPaths = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($manifest in $files | Where-Object Name -EQ 'manifest.json') {
        $checkedPath = $manifest.FullName
        $relative = [IO.Path]::GetRelativePath($rootPath, $manifest.FullName)
        $parts = $relative -split '[/\\]'
        if ($parts.Count -notin 2, 3) {
            throw "Desteklenmeyen manifest yolu: $($manifest.FullName)"
        }
        try {
            $data = Get-Content -LiteralPath $manifest.FullName -Raw -Encoding utf8 | ConvertFrom-Json -AsHashtable
        } catch {
            throw "Manifest okunamadı: $($manifest.FullName)"
        }
        if ($data -isnot [Collections.IDictionary] -or
            $data['encrypted'] -isnot [bool] -or $data['encrypted'] -ne $true) {
            throw "Şifreli model işareti eksik: $($manifest.FullName)"
        }
        if ($data['file'] -isnot [Collections.IDictionary] -or
            $data['file']['path'] -isnot [string] -or
            [string]::IsNullOrWhiteSpace($data['file']['path'])) {
            throw "Model dosya yolu eksik: $($manifest.FullName)"
        }
        $packageRoot = $manifest.Directory.FullName
        $relativePayload = $data['file']['path']
        if ([IO.Path]::IsPathRooted($relativePayload)) {
            throw "Model dosya yolu paket dışında: $($manifest.FullName)"
        }
        $payloadPath = [IO.Path]::GetFullPath((Join-Path $packageRoot $relativePayload))
        $prefix = $packageRoot + [IO.Path]::DirectorySeparatorChar
        if (-not $payloadPath.StartsWith($prefix, [StringComparison]::Ordinal) -or
            -not (Test-Path -LiteralPath $payloadPath -PathType Leaf)) {
            throw "Model dosyası eksik veya paket dışında: $($manifest.FullName)"
        }
        $stream = [IO.File]::OpenRead($payloadPath)
        $checkedPath = $payloadPath
        try {
            $magic = [byte[]]::new(8)
            $count = 0
            while ($count -lt $magic.Length) {
                $read = $stream.Read($magic, $count, $magic.Length - $count)
                if ($read -eq 0) { break }
                $count += $read
            }
            if ($count -ne 8 -or [Text.Encoding]::ASCII.GetString($magic) -cne 'NASOMPK1') {
                throw "Şifreli model başlığı geçersiz: $payloadPath"
            }
        } finally {
            $stream.Dispose()
        }
        $null = $protectedPaths.Add($payloadPath)
    }
    foreach ($onnx in $files | Where-Object Extension -EQ '.onnx') {
        $checkedPath = $onnx.FullName
        if (-not $protectedPaths.Contains($onnx.FullName)) {
            throw "Şifreli manifest ile eşleşmeyen ONNX dosyası: $($onnx.FullName)"
        }
    }
    Write-Output 'Gömülü model paketlerinin şifre denetimi tamamlandı.'
} catch {
    # Ayrıştırıcı ve dosya sistemi hata ayrıntıları sır içerebilir; yayımlanmaz.
    Write-Output '::error::Gömülü model şifre denetimi başarısız; paket yollarını ve biçimini kontrol edin.'
    Write-Output $checkedPath
    exit 1
}
