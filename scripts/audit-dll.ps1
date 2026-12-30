[CmdletBinding()]
param([Parameter(Mandatory)][string]$Package, [Parameter(Mandatory)][string]$Runtime, [switch]$SystemCrt)
$ErrorActionPreference = 'Stop'
$dump = (Get-Command dumpbin.exe -CommandType Application).Source
$images = @(Get-ChildItem -LiteralPath $Package -File | Where-Object Extension -In '.exe','.dll')
$images += Get-ChildItem -LiteralPath $Runtime -Recurse -File | Where-Object Extension -In '.exe','.dll','.so'
$php = (Get-ChildItem -LiteralPath (Join-Path $Runtime 'php') -Directory -ErrorAction Stop).FullName
$apache = Join-Path (Get-ChildItem -LiteralPath (Join-Path $Runtime 'apache') -Directory).FullName 'bin'
$maria = Join-Path (Get-ChildItem -LiteralPath (Join-Path $Runtime 'mariadb') -Directory).FullName 'bin'
$configSource = Join-Path $PSScriptRoot '..\crates\wepelocal-supervisor\src'
$firebirdRequired = Select-String -LiteralPath (Join-Path $configSource 'apache.rs'),(Join-Path $configSource 'wordpress.rs') -Pattern 'firebird' -Quiet
$missing = [Collections.Generic.HashSet[string]]::new()
$imports = [Collections.Generic.HashSet[string]]::new()
foreach ($image in $images) {
    $paths = @($image.DirectoryName)
    if ($image.FullName.StartsWith($maria.Substring(0,$maria.Length-3),[StringComparison]::OrdinalIgnoreCase)) {
        $paths += $maria
    } elseif ($image.DirectoryName -ne $Package) {
        $paths += $php,$apache
    }
    $output = & $dump /nologo /dependents $image.FullName
    if ($LASTEXITCODE) { throw "Cannot inspect $($image.Name)" }
    foreach ($line in $output) {
        if ($line -notmatch '^\s+([a-z0-9._+-]+\.(?:dll|exe|so))\s*$') { continue }
        $dep = $Matches[1].ToLowerInvariant()
        [void]$imports.Add($dep)
        if ($dep -match '^(api|ext)-ms-win-') { continue }
        if ($paths | Where-Object { [IO.File]::Exists((Join-Path $_ $dep)) }) { continue }
        if ([IO.File]::Exists((Join-Path ([Environment]::SystemDirectory) $dep))) {
            if ($dep -notmatch '^(msvcp\d|vcruntime|concrt|vcomp|vccorlib)') { continue }
            if ($SystemCrt -and $dep -match '^(msvcp140|vcruntime140|concrt140)(_[a-z0-9_]+)?\.dll$') { continue }
        }
        if (!$firebirdRequired -and $dep -eq 'fbclient.dll' -and
            $image.FullName -eq (Join-Path $php 'ext\php_pdo_firebird.dll')) {
            Write-Warning 'Optional PHP Firebird driver lacks fbclient.dll. WepeLocal does not enable this driver.'
            continue
        }
        [void]$missing.Add("$($image.Name): $dep")
    }
}
Write-Host "Inspected $($images.Count) images and $($imports.Count) distinct imports."
if (!$imports.Count -or $missing.Count) { throw "Unresolved PE imports: $($missing -join ', ')" }
