# Undoes Setup.ps1: removes the tunnel and the mitmproxy CA. WireGuard itself stays installed.
$ErrorActionPreference = 'Continue'
& 'C:\Program Files\WireGuard\wireguard.exe' /uninstalltunnelservice kakaolab
Get-ChildItem Cert:\LocalMachine\Root | Where-Object Thumbprint -eq '3E24AE5CA0A494A419CE3A61DE8D268218004DCA' | Remove-Item
Remove-Item 'C:\ProgramData\KakaoLab\kakaolab.conf' -ErrorAction SilentlyContinue
Write-Host "Tunnel and CA removed. Network is direct again."
