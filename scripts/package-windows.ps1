#Requires -Version 5.1
[CmdletBinding()]
param([string]$PackageCache, [switch]$OnlineSetup)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression.FileSystem
$root = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $root
$oldPins = $env:WEPELOCAL_CRT_PINS
$work = $null
try {
    if (!$env:VCToolsRedistDir) { throw 'Enter the VS 2022 x64 Developer PowerShell first.' }
    $version = (Select-String -Path Cargo.toml -Pattern '^version = "([0-9]+\.[0-9]+\.[0-9]+(?:-beta)?)"$').Matches[0].Groups[1].Value
    if ($env:GITHUB_REF_TYPE -eq 'tag' -and $env:GITHUB_REF_NAME -cne "v$version") { throw 'Tag does not match Cargo version.' }
    $dist = Join-Path $root 'dist'
    [void][IO.Directory]::CreateDirectory($dist)
    if ((Get-Item -LiteralPath $dist).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unsafe dist directory.' }
    $name = "WepeLocal-v$version-windows-x64-portable.zip"
    if ($OnlineSetup) { $name = "WepeLocal-v$version-windows-x64-online.zip" }
    $zip = Join-Path $dist $name
    $work = Join-Path $dist ([guid]::NewGuid().ToString('N'))
    $stage = Join-Path $work 'WepeLocal'
    $packages = Join-Path $stage 'resources\packages'
    $crt = Join-Path $stage 'resources\crt'
    [void][IO.Directory]::CreateDirectory((Join-Path $stage 'resources'))
    if ($OnlineSetup) {
        Remove-Item Env:WEPELOCAL_CRT_PINS -ErrorAction SilentlyContinue
    } else {
        [void][IO.Directory]::CreateDirectory($packages)
        [void][IO.Directory]::CreateDirectory($crt)
        $redist = Join-Path $env:VCToolsRedistDir 'x64\Microsoft.VC143.CRT'
        $pins = foreach ($dll in 'msvcp140','msvcp140_1','msvcp140_2','msvcp140_atomic_wait','msvcp140_codecvt_ids','vcruntime140','vcruntime140_1','concrt140') {
            $path = Join-Path $crt "$dll.dll"
            Copy-Item -LiteralPath (Join-Path $redist "$dll.dll") -Destination $path
            $signature = Get-AuthenticodeSignature -LiteralPath $path
            if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch '(^|, )O=Microsoft Corporation(,|$)') { throw "Invalid Microsoft signature: $dll" }
            "$dll.dll:$((Get-FileHash -LiteralPath $path).Hash)"
        }
        Copy-Item -LiteralPath (Join-Path $crt 'vcruntime140.dll') -Destination $stage
        $env:WEPELOCAL_CRT_PINS = $pins -join ';'
    }
    cargo build --workspace --release --locked
    if ($LASTEXITCODE) { throw 'Release build failed.' }
    $bin = Join-Path $root 'spikes\slint-native\target\x86_64-pc-windows-msvc\release'
    foreach ($exe in 'wepelocal.exe','wepelocal-supervisor.exe','wepelocal-cli.exe') {
        Copy-Item -LiteralPath (Join-Path $bin $exe) -Destination $stage
    }
    $info = (Get-Item -LiteralPath (Join-Path $stage 'wepelocal.exe')).VersionInfo
    if ($info.ProductVersion -cne $version -or $info.ProductName -cne 'WepeLocal' -or $info.CompanyName -cne 'Yana Vix') { throw 'Invalid Windows executable metadata.' }
    $manifest = Join-Path $root 'manifests\runtime-manifest.json'
    Copy-Item -LiteralPath $manifest -Destination (Join-Path $stage 'resources')
    $items = (Get-Content -Raw -LiteralPath $manifest | ConvertFrom-Json).artifacts
    if (($items.id | Sort-Object) -join ',' -cne 'adminer,apache,mariadb,php,wordpress,wp-cli') { throw 'Unexpected runtime inventory.' }
    if ($OnlineSetup) { $items = @() }
    foreach ($item in $items) {
        $uri = [uri]$item.url
        $leaf = [IO.Path]::GetFileName($uri.AbsolutePath)
        if ($uri.Scheme -ne 'https' -or $uri.Host -notin 'windows.php.net','www.apachelounge.com','archive.mariadb.org','github.com','downloads.wordpress.org' -or $leaf -notmatch '^[a-z0-9][a-z0-9._-]+$') { throw 'Invalid runtime URL.' }
        $file = Join-Path $packages $leaf
        if ($PackageCache) {
            Copy-Item -LiteralPath (Join-Path $PackageCache $leaf) -Destination $file
        } else {
            & "$env:SystemRoot\System32\curl.exe" --disable --fail --silent --show-error --location --proto '=https' --proto-redir '=https' --max-redirs 4 --max-time 300 --max-filesize $item.size --output $file -- $item.url
            if ($LASTEXITCODE) { throw "Download failed: $leaf" }
        }
        if ((Get-Item -LiteralPath $file).Length -ne $item.size -or (Get-FileHash -LiteralPath $file).Hash -ne $item.sha256) { throw "Integrity failure: $leaf" }
    }
    & "$PSScriptRoot\collect-licenses.ps1" -Stage $stage -OnlineSetup:$OnlineSetup
    Copy-Item -LiteralPath 'THIRD-PARTY-NOTICES.md' -Destination (Join-Path $stage 'THIRD-PARTY-NOTICES.txt')
    Copy-Item -LiteralPath LICENSE -Destination $stage
    $instructions = if ($OnlineSetup) { 'online.txt' } else { 'portable.txt' }
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot $instructions) -Destination (Join-Path $stage 'README.txt')
    $candidate = Join-Path $work $name
    [IO.Compression.ZipFile]::CreateFromDirectory($stage,$candidate,[IO.Compression.CompressionLevel]::Optimal,$true)
    $hash = (Get-FileHash -LiteralPath $candidate).Hash.ToLowerInvariant()
    $expanded = (Get-ChildItem -LiteralPath $stage -File -Recurse | Measure-Object Length -Sum).Sum
    Write-Host "ZIP bytes: $((Get-Item -LiteralPath $candidate).Length); expanded bytes: $expanded; SHA256: $hash"
    Move-Item -LiteralPath $candidate -Destination $zip -Force
    Set-Content -LiteralPath (Join-Path $dist 'SHA256SUMS.txt') -Value "$hash  $name" -Encoding ascii
} finally {
    $env:WEPELOCAL_CRT_PINS = $oldPins
    Pop-Location
    if ($work -and (Test-Path -LiteralPath $work)) { Remove-Item -LiteralPath $work -Recurse -Force }
}
