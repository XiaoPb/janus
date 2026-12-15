[CmdletBinding()]
param(
    [Parameter(Mandatory)][string] $Path,
    [Parameter(Mandatory)][ValidatePattern('^[0-9A-Fa-f]{40}$')][string] $Thumbprint,
    [switch] $Development,
    [uri] $TimestampServer
)
$ErrorActionPreference = 'Stop'
$path = (Get-Item -LiteralPath $Path).FullName
if ([IO.Path]::GetExtension($path) -ine '.exe') { throw 'Expected a Windows EXE.' }
$cert = Get-Item -LiteralPath "Cert:\CurrentUser\My\$Thumbprint"
$now = Get-Date
$eku = $cert.EnhancedKeyUsageList | Where-Object ObjectId -eq '1.3.6.1.5.5.7.3.3'
if (!$cert.HasPrivateKey -or !$eku -or $cert.NotBefore -gt $now -or $cert.NotAfter -le $now) {
    throw 'The selected certificate cannot sign code or is not currently valid.'
}
if ($Development) {
    if ($cert.Subject -cne 'CN=Janus Local Development' -or $cert.Subject -cne $cert.Issuer) {
        throw 'Development mode requires the dedicated Janus self-signed certificate.'
    }
} else {
    if ($cert.Subject -eq $cert.Issuer -or !$TimestampServer -or $TimestampServer.Scheme -ne 'https') {
        throw 'Release signing requires a non-self-signed certificate and HTTPS timestamp service.'
    }
    $chain = [Security.Cryptography.X509Certificates.X509Chain]::new()
    try {
        if (!$chain.Build($cert)) { throw 'Release signing certificate does not chain to a trusted root.' }
    } finally { $chain.Dispose() }
}
$params = @{ LiteralPath = $path; Certificate = $cert; HashAlgorithm = 'SHA256' }
if (!$Development) { $params.TimestampServer = $TimestampServer.AbsoluteUri }
$null = Set-AuthenticodeSignature @params
$sig = Get-AuthenticodeSignature -LiteralPath $path
if ($sig.SignatureType -ne 'Authenticode' -or $sig.SignerCertificate.Thumbprint -ne $Thumbprint) {
    throw 'Expected embedded Authenticode signature is missing.'
}
if ($Development) {
    # Trust is deliberately not installed; Windows may report an untrusted root.
    if ($sig.Status -notin @('Valid', 'NotTrusted', 'UnknownError')) { throw "Signature check failed: $($sig.StatusMessage)" }
    Write-Host "Development signature embedded (Windows trust status: $($sig.Status)): $path"
} else {
    if ($sig.Status -ne 'Valid' -or !$sig.TimeStamperCertificate) {
        throw "Trusted timestamped Authenticode signature required: $($sig.StatusMessage)"
    }
    Write-Host "Trusted timestamped signature verified: $path"
}
