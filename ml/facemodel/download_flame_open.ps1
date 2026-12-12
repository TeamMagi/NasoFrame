<#
.SYNOPSIS
    FLAME 2023 Open modelini kimlik doğrulamalı olarak indirir, clean-room çıkarır ve .nfm'ye çevirir.

.DESCRIPTION
    ADR 0003 ve docs/lisanslar/flame-2023-open-2026-12-12.txt uyarınca yalnızca
    FLAME 2023 Open paketini (Open Model License / CC-BY-4.0 tabanlı) kullanır.
    Standart FLAME (2017/2019/2020/2023) ve doku/albedo dosyaları çıkarılmaz.
    Parola yalnız HTTP POST isteği anında bellek içinde çözülür, asla yazdırılmaz
    veya diske kaydedilmez.
#>
param(
    [string]$OutDir = "models/flame",
    [string]$ZipPath = "",
    [string]$PythonExe = "data/gor3/venv/Scripts/python.exe",
    [switch]$SkipRustParity
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

# PowerShell 5.1 uyumluluğu için TLS 1.2 etkinleştirilir.
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

$DownloadUrl = "https://download.is.tue.mpg.de/download.php?domain=flame&sfile=FLAME2023Open.zip&resume=1"
$TopologyContractRelPath = "docs/contracts/topology/flame2023_open.topology.json"
$RepoRoot = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot "..\.."))

function Resolve-PythonExecutable {
    param(
        [Parameter(Mandatory = $true)][string]$Candidate,
        [Parameter(Mandatory = $true)][string]$RootDir
    )
    $cwdPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Candidate)
    if (Test-Path -LiteralPath $cwdPath -PathType Leaf) {
        return (Resolve-Path -LiteralPath $cwdPath).Path
    }
    if (-not [System.IO.Path]::IsPathRooted($Candidate)) {
        $repoCandidate = Join-Path $RootDir $Candidate
        if (Test-Path -LiteralPath $repoCandidate -PathType Leaf) {
            return (Resolve-Path -LiteralPath $repoCandidate).Path
        }
    }
    $cmd = Get-Command $Candidate -ErrorAction SilentlyContinue
    if ($null -ne $cmd -and -not [string]::IsNullOrWhiteSpace($cmd.Source)) {
        return $cmd.Source
    }
    [Console]::Error.WriteLine("HATA: Python yürütülebilir dosyası bulunamadı: $Candidate")
    exit 1
}

function Test-ZipSignature {
    param(
        [Parameter(Mandatory = $true)][string]$Path
    )
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        return $false
    }
    $header = New-Object byte[] 4
    $stream = [System.IO.File]::OpenRead($Path)
    try {
        $bytesRead = $stream.Read($header, 0, 4)
    }
    finally {
        $stream.Dispose()
    }
    if ($bytesRead -lt 4) {
        return $false
    }
    # ZIP yerel dosya başlığı imzası: PK\x03\x04
    return ($header[0] -eq 0x50 -and $header[1] -eq 0x4B -and $header[2] -eq 0x03 -and $header[3] -eq 0x04)
}

function Invoke-FlameZipDownload {
    param(
        [Parameter(Mandatory = $true)][string]$Url,
        [Parameter(Mandatory = $true)][string]$DestinationZip
    )
    Add-Type -AssemblyName System.Net.Http

    $username = $env:FLAME_USERNAME
    if ([string]::IsNullOrWhiteSpace($username)) {
        $username = Read-Host "FLAME (flame.is.tue.mpg.de) e-posta"
    }
    if ([string]::IsNullOrWhiteSpace($username)) {
        [Console]::Error.WriteLine("HATA: FLAME kullanıcı e-posta adresi boş olamaz.")
        exit 1
    }

    $securePassword = $null
    $useEnvPassword = -not [string]::IsNullOrEmpty($env:FLAME_PASSWORD)
    if (-not $useEnvPassword) {
        $securePassword = Read-Host "FLAME parolası" -AsSecureString
        if ($null -eq $securePassword -or $securePassword.Length -eq 0) {
            if ($null -ne $securePassword) { $securePassword.Dispose() }
            [Console]::Error.WriteLine("HATA: FLAME parolası boş olamaz.")
            exit 1
        }
    }

    $ptr = [IntPtr]::Zero
    $plainPassword = $null
    $encodedUser = $null
    $encodedPass = $null
    $formBody = $null
    $content = $null
    $handler = $null
    $client = $null
    $response = $null

    try {
        try {
            if ($useEnvPassword) {
                $plainPassword = $env:FLAME_PASSWORD
            } else {
                $ptr = [System.Runtime.InteropServices.Marshal]::SecureStringToGlobalAllocUnicode($securePassword)
                $plainPassword = [System.Runtime.InteropServices.Marshal]::PtrToStringAuto($ptr)
            }

            $encodedUser = [System.Net.WebUtility]::UrlEncode($username.Trim())
            $encodedPass = [System.Net.WebUtility]::UrlEncode($plainPassword)
            $formBody = "username=$encodedUser&password=$encodedPass"
            $content = New-Object System.Net.Http.StringContent($formBody, [System.Text.Encoding]::UTF8, "application/x-www-form-urlencoded")

            $handler = New-Object System.Net.Http.HttpClientHandler
            $handler.AllowAutoRedirect = $true
            $client = New-Object System.Net.Http.HttpClient($handler)
            $client.Timeout = [TimeSpan]::FromMinutes(15)

            Write-Host "[İNDİRİLİYOR] FLAME2023Open.zip <- $Url"
            $response = $client.PostAsync($Url, $content).GetAwaiter().GetResult()
        }
        finally {
            $plainPassword = $null
            $encodedPass = $null
            $formBody = $null
            $encodedUser = $null
            if ($ptr -ne [IntPtr]::Zero) {
                [System.Runtime.InteropServices.Marshal]::ZeroFreeGlobalAllocUnicode($ptr)
                $ptr = [IntPtr]::Zero
            }
            if ($null -ne $securePassword) {
                $securePassword.Dispose()
                $securePassword = $null
            }
            if ($null -ne $content) {
                $content.Dispose()
                $content = $null
            }
        }

        if (-not $response.IsSuccessStatusCode) {
            $statusCode = [int]$response.StatusCode
            [Console]::Error.WriteLine("HATA: FLAME indirme isteği başarısız oldu (HTTP $statusCode).")
            exit 1
        }

        $responseStream = $response.Content.ReadAsStreamAsync().GetAwaiter().GetResult()
        try {
            $fileStream = [System.IO.File]::Create($DestinationZip)
            try {
                $responseStream.CopyTo($fileStream)
            }
            finally {
                $fileStream.Dispose()
            }
        }
        finally {
            $responseStream.Dispose()
        }
    }
    finally {
        if ($null -ne $response) { $response.Dispose() }
        if ($null -ne $client) { $client.Dispose() }
        if ($null -ne $handler) { $handler.Dispose() }
    }
}

function Expand-FlameOpenCleanRoom {
    param(
        [Parameter(Mandatory = $true)][string]$ArchivePath,
        [Parameter(Mandatory = $true)][string]$DestinationDir
    )
    Add-Type -AssemblyName System.IO.Compression.FileSystem

    # Clean-room (ADR 0003): yalnızca FLAME 2023 Open ana model ve readme dosyalarına izin verilir;
    # olası doku/albedo veya standart (ticari olmayan) FLAME dosyaları kesinlikle çıkarılmaz.
    $allowedFileNames = @(
        "flame2023_Open.pkl",
        "FLAME2023_Open Readme.pdf"
    )

    $destRootFull = [System.IO.Path]::GetFullPath($DestinationDir)
    $destRootPrefix = $destRootFull.TrimEnd([System.IO.Path]::DirectorySeparatorChar, [System.IO.Path]::AltDirectorySeparatorChar) + [System.IO.Path]::DirectorySeparatorChar

    $extractedCount = 0
    $skippedCount = 0
    $archive = [System.IO.Compression.ZipFile]::OpenRead($ArchivePath)
    try {
        foreach ($entry in $archive.Entries) {
            if ($entry.FullName.EndsWith("/") -or $entry.FullName.EndsWith("\") -or [string]::IsNullOrEmpty($entry.Name)) {
                continue
            }

            $segments = $entry.FullName -split '[/\\]'
            if ([System.IO.Path]::IsPathRooted($entry.FullName) -or ($entry.FullName -match '^[A-Za-z]:') -or ($segments -contains "..")) {
                Write-Warning "[ATLANDI - güvenli olmayan arşiv yolu] $($entry.FullName)"
                $skippedCount++
                continue
            }

            $fileName = [System.IO.Path]::GetFileName($entry.FullName)
            if ($allowedFileNames -ccontains $fileName) {
                $targetPath = [System.IO.Path]::GetFullPath((Join-Path $destRootFull $fileName))
                if (-not $targetPath.StartsWith($destRootPrefix, [System.StringComparison]::OrdinalIgnoreCase)) {
                    Write-Warning "[ATLANDI - hedef dizin dışı] $($entry.FullName)"
                    $skippedCount++
                    continue
                }
                [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $targetPath, $true)
                Write-Host "[ÇIKARILDI - clean-room] $fileName"
                $extractedCount++
            } else {
                Write-Warning "[ATLANDI - clean-room ADR 0003] Doku/albedo veya standart FLAME dosyası çıkarılmadı: $($entry.FullName)"
                $skippedCount++
            }
        }
    }
    finally {
        $archive.Dispose()
    }

    Write-Host "[CLEAN-ROOM] Çıkarılan dosya: $extractedCount, atlanan dosya: $skippedCount"
}

function Invoke-CheckedCommand {
    param(
        [Parameter(Mandatory = $true)][string]$FilePath,
        [Parameter(Mandatory = $true)][string[]]$Arguments,
        [Parameter(Mandatory = $true)][string]$StepName
    )
    & $FilePath @Arguments
    $exitCode = $LASTEXITCODE
    if ($exitCode -ne 0) {
        [Console]::Error.WriteLine("HATA: $StepName başarısız oldu (çıkış kodu: $exitCode).")
        exit $exitCode
    }
}

if ([System.IO.Path]::IsPathRooted($OutDir)) {
    $ResolvedOutDirInput = $OutDir
} else {
    $ResolvedOutDirInput = Join-Path $RepoRoot $OutDir
}
New-Item -ItemType Directory -Force -Path $ResolvedOutDirInput | Out-Null
$ResolvedOutDir = (Resolve-Path -LiteralPath $ResolvedOutDirInput).Path
$ResolvedPython = Resolve-PythonExecutable -Candidate $PythonExe -RootDir $RepoRoot

$PklPath = Join-Path $ResolvedOutDir "flame2023_Open.pkl"
$NfmPath = Join-Path $ResolvedOutDir "flame2023_open.nfm"
$ParityPath = Join-Path $ResolvedOutDir "flame2023_open_parity.json"

if (-not [string]::IsNullOrWhiteSpace($ZipPath)) {
    $ResolvedZipPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($ZipPath)
    if (-not (Test-Path -LiteralPath $ResolvedZipPath -PathType Leaf)) {
        [Console]::Error.WriteLine("HATA: Belirtilen ZIP dosyası bulunamadı: $ResolvedZipPath")
        exit 1
    }
    if (-not (Test-ZipSignature -Path $ResolvedZipPath)) {
        [Console]::Error.WriteLine("HATA: Belirtilen dosya geçerli bir ZIP arşivi değil (PK\x03\x04 imzası yok): $ResolvedZipPath")
        exit 1
    }
    Write-Host "[ARŞİV] Yerel ZIP kullanılıyor: $ResolvedZipPath"
    Expand-FlameOpenCleanRoom -ArchivePath $ResolvedZipPath -DestinationDir $ResolvedOutDir
} elseif (Test-Path -LiteralPath $PklPath -PathType Leaf) {
    Write-Host "[MEVCUT] $PklPath diskte bulundu; indirme ve çıkarma atlanıyor."
} else {
    $tempZip = Join-Path ([System.IO.Path]::GetTempPath()) ("flame2023_open_" + [System.Guid]::NewGuid().ToString("N") + ".zip")
    try {
        Invoke-FlameZipDownload -Url $DownloadUrl -DestinationZip $tempZip
        if (-not (Test-ZipSignature -Path $tempZip)) {
            if (Test-Path -LiteralPath $tempZip) {
                Remove-Item -LiteralPath $tempZip -Force -ErrorAction SilentlyContinue
            }
            [Console]::Error.WriteLine(
                "HATA: İndirilen yanıt geçerli bir ZIP arşivi değil (sunucu büyük olasılıkla HTML giriş veya hata sayfası döndürdü). " +
                "https://flame.is.tue.mpg.de üzerinden hesap kaydı oluşturup FLAME 2023 Open için Open Model License onayını vermeniz ve geçerli kimlik bilgilerini kullanmanız gerekir."
            )
            exit 1
        }
        Expand-FlameOpenCleanRoom -ArchivePath $tempZip -DestinationDir $ResolvedOutDir
    }
    finally {
        if (Test-Path -LiteralPath $tempZip) {
            Remove-Item -LiteralPath $tempZip -Force -ErrorAction SilentlyContinue
        }
    }
}

if (-not (Test-Path -LiteralPath $PklPath -PathType Leaf)) {
    [Console]::Error.WriteLine("HATA: Clean-room çıkarma sonrasında beklenen dosya bulunamadı: $PklPath")
    exit 1
}

Push-Location -LiteralPath $RepoRoot
try {
    Write-Host "[DÖNÜŞTÜRME] flame2023_Open.pkl -> flame2023_open.nfm"
    Invoke-CheckedCommand -FilePath $ResolvedPython -Arguments @("ml/facemodel/flame_to_nfm.py", $PklPath, "--out", $NfmPath) -StepName "flame_to_nfm.py"

    Write-Host "[PARİTE FİKSTÜRÜ] flame2023_open.nfm -> flame2023_open_parity.json"
    Invoke-CheckedCommand -FilePath $ResolvedPython -Arguments @("ml/facemodel/make_parity_fixture.py", $NfmPath, $ParityPath) -StepName "make_parity_fixture.py"

    Write-Host "[TOPOLOJİ DOĞRULAMA] ml.synth.model.load_face_asset"
    $verifyScript = "import sys; from pathlib import Path; from ml.synth.model import load_face_asset; asset = load_face_asset(Path(sys.argv[1]), Path(sys.argv[2])); assert asset.vertex_count == 5023 and asset.face_count == 9976 and asset.template_hash == '632527ca26eb64ae'; print('[DOGRULANDI]', asset.vertex_count, asset.face_count, asset.template_hash)"
    Invoke-CheckedCommand -FilePath $ResolvedPython -Arguments @("-c", $verifyScript, $NfmPath, $TopologyContractRelPath) -StepName "load_face_asset topoloji doğrulaması"

    $defaultFlameDir = (Join-Path $RepoRoot "models\flame").TrimEnd('\', '/')
    $normalizedOutDir = $ResolvedOutDir.TrimEnd('\', '/')
    if ($SkipRustParity) {
        Write-Host "[ATLANDI] -SkipRustParity nedeniyle Rust parite testi çalıştırılmadı."
    } elseif ($normalizedOutDir -ine $defaultFlameDir) {
        Write-Warning "[ATLANDI] Özel -OutDir ($ResolvedOutDir) kullanıldığı için Rust parite testi atlandı: crates/facemodel/tests/parity.rs varsayılan olarak models/flame/flame2023_open.nfm yolunu sabit kodlar."
    } else {
        Write-Host "[RUST PARİTE] cargo test -p naso-facemodel --test parity"
        $oldPath = $env:PATH
        try {
            if (-not [string]::IsNullOrEmpty($oldPath)) {
                $pathEntries = @($oldPath -split [System.IO.Path]::PathSeparator | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
                $hasLegacyMinGw = $false
                $filteredEntries = New-Object System.Collections.Generic.List[string]
                foreach ($entry in $pathEntries) {
                    $normalized = $entry.Trim().Trim('"').TrimEnd('\', '/')
                    if ($normalized -ieq "C:\MinGW\bin") {
                        $hasLegacyMinGw = $true
                    } else {
                        $filteredEntries.Add($entry)
                    }
                }
                if ($hasLegacyMinGw) {
                    $dlltools = @(Get-Command dlltool -All -ErrorAction SilentlyContinue | Where-Object {
                        $_.CommandType -eq "Application" -and -not [string]::IsNullOrWhiteSpace($_.Source)
                    })
                    $hasOtherDlltool = $false
                    foreach ($cmd in $dlltools) {
                        $dir = [System.IO.Path]::GetDirectoryName($cmd.Source)
                        if (-not [string]::IsNullOrWhiteSpace($dir) -and ($dir.TrimEnd('\', '/') -ine "C:\MinGW\bin")) {
                            $hasOtherDlltool = $true
                            break
                        }
                    }
                    if ($hasOtherDlltool) {
                        $env:PATH = [string]::Join([System.IO.Path]::PathSeparator, $filteredEntries)
                        Write-Host "[ORTAM] Alternatif dlltool.exe mevcut; bozuk C:\MinGW\bin geçici olarak PATH dışına çıkarıldı."
                    }
                }
            }
            Invoke-CheckedCommand -FilePath "cargo" -Arguments @("test", "-p", "naso-facemodel", "--test", "parity") -StepName "cargo test -p naso-facemodel --test parity"
        }
        finally {
            $env:PATH = $oldPath
        }
    }
}
finally {
    Pop-Location
}

Write-Host "[TAMAMLANDI] FLAME 2023 Open indirme/dönüştürme/doğrulama zinciri başarıyla bitti: $NfmPath"
