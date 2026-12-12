<#
.SYNOPSIS
    Poly Haven CC0 1k HDRI paketini idempotent olarak indirir ve manifest.json üretir.

.DESCRIPTION
    NasoFrame sentetik yüz veri hattı (ml/synth) için sabitlenmiş 16 adet Poly Haven
    CC0 1k Radiance RGBE (.hdr) ortam haritasını indirir, MD5 ve boyut doğrulaması
    yapar ve SHA-256 özetleriyle data/hdri/manifest.json dosyasını oluşturur.
    Poly Haven varlıklarının tamamı CC0-1.0 lisanslıdır (https://polyhaven.com/license).
#>
param(
    [string]$OutDir = "data/hdri"
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

# PowerShell 5.1 uyumluluğu için TLS 1.2 zorunlu kılınır.
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

$Assets = @(
    # 5 stüdyo / yumuşak ışık
    @{ id = "studio_small_08";      category = "studio" }
    @{ id = "studio_small_09";      category = "studio" }
    @{ id = "photo_studio_01";      category = "studio" }
    @{ id = "white_studio_06";      category = "studio" }
    @{ id = "brown_photostudio_04"; category = "studio" }
    # 5 klinik / ofis / oda / pencere ışığı iç mekan
    @{ id = "hospital_room";        category = "clinic_office_indoor" }
    @{ id = "surgery";              category = "clinic_office_indoor" }
    @{ id = "poly_haven_studio";    category = "clinic_office_indoor" }
    @{ id = "small_empty_room_3";   category = "clinic_office_indoor" }
    @{ id = "lebombo";              category = "clinic_office_indoor" }
    # 3 sıcak / loş iç mekan
    @{ id = "comfy_cafe";           category = "warm_dim_indoor" }
    @{ id = "warm_restaurant_night"; category = "warm_dim_indoor" }
    @{ id = "hotel_room";           category = "warm_dim_indoor" }
    # 3 dış mekan (kapalı hava / parçalı bulutlu / açık gün ışığı)
    @{ id = "urban_courtyard_02";   category = "outdoor" }
    @{ id = "museumplein";          category = "outdoor" }
    @{ id = "wide_street_01";       category = "outdoor" }
)

$Headers = @{
    "User-Agent" = "NasoFrame-HDRI-Downloader/1.0"
}

function Get-FileHashLower {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][ValidateSet("MD5", "SHA256")][string]$Algorithm
    )
    return (Get-FileHash -LiteralPath $Path -Algorithm $Algorithm).Hash.ToLowerInvariant()
}

function Ensure-HdriAsset {
    param(
        [Parameter(Mandatory = $true)][hashtable]$Asset,
        [Parameter(Mandatory = $true)][string]$TargetDir
    )

    $assetId = $Asset.id
    $apiUrl = "https://api.polyhaven.com/files/$assetId"
    $response = Invoke-RestMethod -Uri $apiUrl -Headers $Headers -Method Get

    $hdriObj = $null
    $oneK = $null
    $hdrMeta = $null
    if ($null -ne $response -and $null -ne $response.PSObject.Properties["hdri"]) {
        $hdriObj = $response.hdri
    }
    if ($null -ne $hdriObj -and $null -ne $hdriObj.PSObject.Properties["1k"]) {
        $oneK = $hdriObj."1k"
    }
    if ($null -ne $oneK -and $null -ne $oneK.PSObject.Properties["hdr"]) {
        $hdrMeta = $oneK.hdr
    }
    if ($null -eq $hdrMeta) {
        throw "Poly Haven API yanitinda '$assetId' icin hdri.1k.hdr alani bulunamadi: $apiUrl"
    }
    if (
        $null -eq $hdrMeta.PSObject.Properties["url"] -or
        $null -eq $hdrMeta.PSObject.Properties["md5"] -or
        $null -eq $hdrMeta.PSObject.Properties["size"]
    ) {
        throw "Poly Haven API '$assetId' icin gecersiz dosya ust verisi dondurdu."
    }

    $downloadUrl = [string]$hdrMeta.url
    $expectedMd5 = ([string]$hdrMeta.md5).ToLowerInvariant()
    $expectedBytes = [int64]$hdrMeta.size

    if ([string]::IsNullOrWhiteSpace($downloadUrl) -or [string]::IsNullOrWhiteSpace($expectedMd5) -or $expectedBytes -le 0) {
        throw "Poly Haven API '$assetId' icin gecersiz dosya ust verisi dondurdu."
    }

    $filename = "${assetId}_1k.hdr"
    $targetPath = Join-Path $TargetDir $filename
    $needsDownload = $true

    if (Test-Path -LiteralPath $targetPath -PathType Leaf) {
        $existingBytes = (Get-Item -LiteralPath $targetPath).Length
        $existingMd5 = Get-FileHashLower -Path $targetPath -Algorithm "MD5"
        if ($existingBytes -eq $expectedBytes -and $existingMd5 -eq $expectedMd5) {
            Write-Host "[MEVCUT] $filename ($existingBytes bayt, MD5 dogrulandi)"
            $needsDownload = $false
        } else {
            Write-Warning "[YENIDEN INDIR] $filename mevcut fakat MD5/boyut uyusmuyor (beklenen=$expectedMd5/$expectedBytes, mevcut=$existingMd5/$existingBytes)"
        }
    }

    if ($needsDownload) {
        $tmpPath = "$targetPath.tmp"
        if (Test-Path -LiteralPath $tmpPath) {
            Remove-Item -LiteralPath $tmpPath -Force
        }
        try {
            Write-Host "[INDIRILIYOR] $filename <- $downloadUrl"
            Invoke-WebRequest -Uri $downloadUrl -OutFile $tmpPath -Headers $Headers -UseBasicParsing
            $actualBytes = (Get-Item -LiteralPath $tmpPath).Length
            $actualMd5 = Get-FileHashLower -Path $tmpPath -Algorithm "MD5"
            if ($actualBytes -ne $expectedBytes -or $actualMd5 -ne $expectedMd5) {
                throw "Indirme dogrulamasi basarisiz ($filename): beklenen=$expectedMd5/$expectedBytes, alinan=$actualMd5/$actualBytes"
            }
            Move-Item -LiteralPath $tmpPath -Destination $targetPath -Force
            Write-Host "[INDIRILDI] $filename ($actualBytes bayt, MD5=$actualMd5)"
        } finally {
            if (Test-Path -LiteralPath $tmpPath) {
                Remove-Item -LiteralPath $tmpPath -Force -ErrorAction SilentlyContinue
            }
        }
    }

    $finalBytes = [int64](Get-Item -LiteralPath $targetPath).Length
    $finalMd5 = Get-FileHashLower -Path $targetPath -Algorithm "MD5"
    $finalSha256 = Get-FileHashLower -Path $targetPath -Algorithm "SHA256"

    return [ordered]@{
        id       = $assetId
        category = $Asset.category
        url      = $downloadUrl
        license  = "CC0-1.0"
        md5      = $finalMd5
        sha256   = $finalSha256
        bytes    = $finalBytes
        filename = $filename
    }
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$ResolvedOutDir = (Resolve-Path -LiteralPath $OutDir).Path

$ManifestEntries = New-Object System.Collections.Generic.List[object]
foreach ($asset in $Assets) {
    $entry = Ensure-HdriAsset -Asset $asset -TargetDir $ResolvedOutDir
    $ManifestEntries.Add($entry)
}

$Manifest = [ordered]@{
    schema_version = 1
    source         = "https://polyhaven.com/hdris"
    license        = "CC0-1.0"
    resolution     = "1k"
    format         = "hdr"
    count          = $ManifestEntries.Count
    generated_at   = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
    assets         = $ManifestEntries.ToArray()
}

$ManifestPath = Join-Path $ResolvedOutDir "manifest.json"
$ManifestJson = $Manifest | ConvertTo-Json -Depth 5
# UTF-8 BOMsuz yazim (Python json.loads uyumlulugu icin).
$Utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($ManifestPath, $ManifestJson + "`n", $Utf8NoBom)

Write-Host "[TAMAMLANDI] $($ManifestEntries.Count) HDRI dogrulandi, manifest yazildi: $ManifestPath"
