[CmdletBinding()]
param([Parameter(Mandatory)] [string] $Installer)

$ErrorActionPreference = 'Stop'
$msi = Get-Item -LiteralPath $Installer
$installed = Join-Path $env:ProgramFiles 'NasoFrame'
if (Test-Path -LiteralPath $installed) { throw 'İlk kurulum sınaması için NasoFrame dizini boş bir makine gerekiyor.' }

$log = Join-Path $env:RUNNER_TEMP 'nasoframe-msi-install.log'
$arguments = @('/i', ('"{0}"' -f $msi.FullName), '/quiet', '/norestart', '/L*v', ('"{0}"' -f $log))
$setup = Start-Process -FilePath 'msiexec.exe' -ArgumentList $arguments -Wait -PassThru -WindowStyle Hidden
if ($setup.ExitCode -ne 0) {
    if (Test-Path -LiteralPath $log -PathType Leaf) { Get-Content -LiteralPath $log -Tail 60 }
    throw "MSI kurulumu başarısız ($($setup.ExitCode))."
}

foreach ($file in 'naso-desktop.exe', 'onnxruntime/onnxruntime.dll', 'onnxruntime/LICENSE', 'onnxruntime/ThirdPartyNotices.txt') {
    if (-not (Test-Path -LiteralPath (Join-Path $installed $file) -PathType Leaf)) {
        throw "Kurulan pakette dosya eksik ($file)."
    }
}

$app = Start-Process -FilePath (Join-Path $installed 'naso-desktop.exe') -WorkingDirectory $installed -PassThru -WindowStyle Hidden
try {
    $ready = $false
    $deadline = [DateTime]::UtcNow.AddSeconds(45)
    while (-not $ready -and [DateTime]::UtcNow -lt $deadline) {
        if ($app.HasExited) { throw "NasoFrame açılışta kapandı ($($app.ExitCode))." }
        $listeners = Get-NetTCPConnection -OwningProcess $app.Id -LocalAddress '127.0.0.1' -State Listen -ErrorAction SilentlyContinue
        foreach ($listener in $listeners) {
            $url = "http://127.0.0.1:$($listener.LocalPort)/v1/health"
            try {
                $response = Invoke-WebRequest -Uri $url -NoProxy -SkipHttpErrorCheck -TimeoutSec 2
                if ($response.StatusCode -eq 401) { $ready = $true; break }
            } catch {
                # Dinleyici açılırken kısa süreli bağlantı hatası olabilir.
            }
        }
        if (-not $ready) { Start-Sleep -Milliseconds 500 }
    }
    if (-not $ready) { throw 'Kurulan uygulamanın loopback API yanıtı alınamadı.' }
    if (-not $app.WaitForInputIdle(15000) -or $app.HasExited) { throw 'NasoFrame pencere olay döngüsüne geçemedi.' }
    Write-Host 'Windows MSI ilk kurulumu, paketlenen ONNX Runtime ve uygulama açılışı doğrulandı.'
} finally {
    if (-not $app.HasExited) {
        $null = $app.CloseMainWindow()
        if (-not $app.WaitForExit(5000)) { Stop-Process -InputObject $app -Force -ErrorAction SilentlyContinue }
    }
}
