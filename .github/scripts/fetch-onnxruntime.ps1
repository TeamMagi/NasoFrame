[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Archive,
    [Parameter(Mandatory)] [string] $Sha256,
    [Parameter(Mandatory)] [string] $Destination
)

$ErrorActionPreference = 'Stop'
$null = New-Item -ItemType Directory -Path $Destination -Force
$archivePath = Join-Path $Destination $Archive
$curl = Get-Command curl -CommandType Application | Select-Object -First 1
& $curl.Source --fail --location --retry 3 --silent --show-error --output $archivePath "https://github.com/microsoft/onnxruntime/releases/download/v1.31.0/$Archive"
if ($LASTEXITCODE -ne 0) { throw "ONNX Runtime arşivi indirilemedi ($LASTEXITCODE)." }

if ((Get-FileHash -LiteralPath $archivePath -Algorithm SHA256).Hash -ne $Sha256) {
    throw "ONNX Runtime SHA-256 doğrulaması başarısız ($Archive)."
}

switch ([IO.Path]::GetExtension($Archive)) {
    '.zip' { Expand-Archive -LiteralPath $archivePath -DestinationPath $Destination }
    '.tgz' {
        tar -xzf $archivePath -C $Destination
        if ($LASTEXITCODE -ne 0) { throw "ONNX Runtime arşivi açılamadı ($LASTEXITCODE)." }
    }
    default { throw "Beklenmeyen ONNX Runtime arşiv biçimi ($Archive)." }
}

$root = Join-Path $Destination ([IO.Path]::GetFileNameWithoutExtension($Archive))
(Resolve-Path -LiteralPath $root).ProviderPath
