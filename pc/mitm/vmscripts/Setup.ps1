# Routes this VM through the host's mitmproxy (WireGuard mode) and trusts its CA.
$ErrorActionPreference = 'Stop'
$src = $PSScriptRoot
$msi = Join-Path $src 'wireguard-amd64-1.1.1.msi'
$sig = Get-AuthenticodeSignature $msi
if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'WireGuard LLC') {
    throw "WireGuard installer signature check failed: $($sig.Status) $($sig.SignerCertificate.Subject)"
}
Write-Host "[1/3] WireGuard signature OK: $($sig.SignerCertificate.Subject)"
$p = Start-Process msiexec.exe -ArgumentList "/i `"$msi`" /qn /norestart DO_NOT_LAUNCH=1" -Wait -PassThru
if ($p.ExitCode -ne 0) { throw "msiexec exit $($p.ExitCode)" }
Write-Host "[2/3] WireGuard installed"
Import-Certificate -FilePath (Join-Path $src 'mitmproxy-ca-cert.cer') -CertStoreLocation Cert:\LocalMachine\Root | Out-Null
$dir = 'C:\ProgramData\KakaoLab'
New-Item -ItemType Directory -Force $dir | Out-Null
Copy-Item (Join-Path $src 'kakaolab.conf') (Join-Path $dir 'kakaolab.conf') -Force
& 'C:\Program Files\WireGuard\wireguard.exe' /installtunnelservice (Join-Path $dir 'kakaolab.conf')
Start-Sleep -Seconds 3
Write-Host "[3/3] CA trusted, tunnel 'kakaolab' installed:"
Get-Service 'WireGuardTunnel$kakaolab' | Format-Table -AutoSize Name, Status
Write-Host "Done. Now quit KakaoTalk completely (tray icon > Exit) and start it again."
