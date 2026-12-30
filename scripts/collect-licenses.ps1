#requires -Version 5.1
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Stage, [switch]$OnlineSetup)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($Stage -notmatch '^[a-z]:[\\/]') { throw 'Stage must be an absolute local Windows path.' }
$root = Split-Path -Parent $PSScriptRoot
$stageDir = Get-Item -LiteralPath $Stage
$packages = Join-Path $stageDir.FullName 'resources\packages'
$destination = Join-Path $stageDir.FullName 'licenses'
if (Test-Path -LiteralPath $destination) { throw 'Use a fresh stage without a licenses directory.' }
$manifest = Get-Content -LiteralPath (Join-Path $root 'manifests\runtime-manifest.json') -Raw -Encoding UTF8 | ConvertFrom-Json
Add-Type -AssemblyName System.IO.Compression
$utf8 = [Text.UTF8Encoding]::new($false, $true)
$notice = '^(?:licen[cs]es?|unlicense|copying|copyright|notices?|ofl|credits|attributions?|third[-_. ]party(?:[-_. ]notices?)?|readme-redist-bins)(?:[-_. ][a-z0-9_-]+)*(?:\.txt|\.md|\.rst|\.spdx)?$'
$work = Join-Path $stageDir.FullName ('.licenses-' + [guid]::NewGuid().ToString('N'))
$index = [Collections.Generic.List[object]]::new()
$supplements = Join-Path $root 'manifests\licenses'
$rustNotices = Get-Content -Raw -LiteralPath (Join-Path $supplements 'rust.json') | ConvertFrom-Json

function Add-Supplement([string]$Name) {
    if ($Name -notmatch '^[a-z0-9][a-z0-9_.-]*\.txt$') { throw 'Invalid notice filename.' }
    Save-Notice ([IO.File]::OpenRead((Join-Path $supplements $Name))) $Name
}

function Save-Notice([IO.Stream]$Stream, [string]$Name) {
    $buffer = [IO.MemoryStream]::new()
    try {
        $chunk = [byte[]]::new(16384)
        while (($n = $Stream.Read($chunk, 0, $chunk.Length)) -gt 0) {
            if ($buffer.Length + $n -gt 4MB) { throw 'Oversized notice.' }
            $buffer.Write($chunk, 0, $n)
        }
        $text = $utf8.GetString($buffer.ToArray())
    } finally { $buffer.Dispose(); $Stream.Dispose() }
    if ([string]::IsNullOrWhiteSpace($text) -or $text -match '[\x00-\x08\x0B\x0E-\x1F]|(?i)\b[a-z]:[\\/]|file:///|\\\\[^\s\\]+\\') {
        throw "Review non-text or local path in notice: $Name"
    }
    $file = '{0:D4}-{1:D3}.txt' -f $index.Count, $files.Count
    [IO.File]::WriteAllText((Join-Path $work $file), $text, $utf8)
    $files.Add([ordered]@{ name = $Name; file = $file })
}

function Add-Component($Kind, $Name, $Version, $License, $Review) {
    if (!$files.Count -and !$Review) { $Review = 'No license text found' }
    if ($Review) { Write-Warning "${Name} ${Version}: $Review" }
    $index.Add([ordered]@{ kind = $Kind; name = $Name; version = $Version; license = $License; review = $Review; texts = $files.ToArray() })
}

Push-Location -LiteralPath $root
$previousEncoding = [Console]::OutputEncoding
try {
    [Console]::OutputEncoding = $utf8
    $json = & cargo metadata --format-version 1 --locked --offline --filter-platform x86_64-pc-windows-msvc
    if ($LASTEXITCODE -ne 0) { throw 'Cargo metadata failed. Check the locked dependency cache.' }
    $metadata = $json | ConvertFrom-Json
} finally { [Console]::OutputEncoding = $previousEncoding; Pop-Location }

$null = New-Item -ItemType Directory -Path $work
try {
    foreach ($crate in ($metadata.packages | Sort-Object name, version)) {
        if ($metadata.workspace_members -contains $crate.id) { continue }
        $files = [Collections.Generic.List[object]]::new()
        $dir = Split-Path -Parent $crate.manifest_path
        $sources = @(Get-ChildItem -LiteralPath $dir -File | Where-Object { $_.Name -match $notice })
        $licenses = Join-Path $dir 'LICENSES'
        if (Test-Path -LiteralPath $licenses -PathType Container) {
            $sources += Get-ChildItem -LiteralPath $licenses -File -Recurse
        }
        if ($crate.license_file) {
            $declared = Join-Path $dir $crate.license_file
            $sources += Get-Item -LiteralPath $declared
        }
        foreach ($source in ($sources | Sort-Object FullName -Unique)) {
            Save-Notice ([IO.File]::OpenRead($source.FullName)) $source.Name
        }
        if (!$files.Count) {
            $pin = $rustNotices.PSObject.Properties["$($crate.name)@$($crate.version)"]
            if ($null -ne $pin) {
                Add-Supplement $pin.Value.file
                if ($pin.Value.file -eq 'lyon.txt') { Add-Supplement 'Apache-2.0.txt' }
            }
        }
        Add-Component 'rust' $crate.name $crate.version $crate.license $null
    }
    if ($OnlineSetup) {
        if ($index.Count -eq 0 -or ($index | Where-Object { $_.review })) { throw 'Incomplete Rust notices.' }
        $checksums = @{}
        foreach ($line in (Get-Content -LiteralPath (Join-Path $root 'Cargo.lock'))) {
            if ($line -eq '[[package]]') { $name = $null; $ver = $null }
            elseif ($line -match '^name = "([^"]+)"$') { $name = $Matches[1] }
            elseif ($line -match '^version = "([^"]+)"$') { $ver = $Matches[1] }
            elseif ($line -match '^checksum = "([a-f0-9]{64})"$') { $checksums["$name-$ver"] = $Matches[1] }
        }
        $version = ($metadata.packages | Where-Object name -eq 'wepelocal-desktop').version
        $sources = Join-Path $root "dist\WepeLocal-v$version-rust-sources.zip"
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $archive = [IO.Compression.ZipFile]::Open($sources, [IO.Compression.ZipArchiveMode]::Create)
        try {
            foreach ($crate in $metadata.packages) {
                if ($metadata.workspace_members -contains $crate.id) { continue }
                $directory = Get-Item -LiteralPath (Split-Path -Parent $crate.manifest_path)
                $registry = $directory.Parent.Parent.Parent.FullName
                $key = "$($crate.name)-$($crate.version)"
                $file = Join-Path $registry "cache\$($directory.Parent.Name)\$key.crate"
                if (!$checksums[$key] -or (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $checksums[$key]) {
                    throw "Source verification failed: $key"
                }
                $null = [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $file, [IO.Path]::GetFileName($file), [IO.Compression.CompressionLevel]::NoCompression)
            }
        } finally { $archive.Dispose() }
        $manifest.artifacts = @()
    }
    foreach ($artifact in $manifest.artifacts) {
        $files = [Collections.Generic.List[object]]::new()
        $url = [uri]$artifact.url
        $leaf = [IO.Path]::GetFileName($url.AbsolutePath)
        if ($url.Scheme -ne 'https' -or $leaf -notmatch '^[a-z0-9][a-z0-9._-]+$') { throw 'Invalid package URL.' }
        $stream = [IO.File]::OpenRead((Join-Path $packages $leaf))
        $review = $null
        try {
            if ($stream.Length -ne $artifact.size -or (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash -ne $artifact.sha256) {
                throw "Package verification failed: $leaf"
            }
            if ($leaf -like '*.zip') {
                $stream.Position = 0
                $zip = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Read)
                try {
                    foreach ($entry in $zip.Entries) {
                        if ($entry.Name -notmatch $notice -or $entry.Name -match '\.(?!txt$|md$|rst$|spdx$)[a-z]+$') { continue }
                        if ($entry.FullName -match '(^/|[:\\]|(^|/)\.\.(/|$))') { throw 'Invalid archive notice name.' }
                        if (!$entry.Length) {
                            $review += "Empty notice: $($entry.FullName); "
                            continue
                        }
                        Save-Notice ($entry.Open()) $entry.FullName
                    }
                } finally { $zip.Dispose() }
            } elseif ($artifact.id -eq 'wp-cli') {
                Add-Supplement "wp-cli-$($artifact.version).txt"
                Add-Supplement "wp-cli-$($artifact.version)-dependencies.txt"
                $review = 'Check PHAR inventory against the bundled notices.'
            } elseif ($artifact.id -eq 'adminer') {
                Add-Supplement "adminer-$($artifact.version).txt"
                Add-Supplement 'Apache-2.0.txt'
            } else { throw "Missing notice rules for $leaf" }
        } finally { $stream.Dispose() }
        Add-Component 'runtime' $artifact.id $artifact.version $artifact.license_id $review
    }
    [IO.File]::WriteAllText((Join-Path $work 'index.json'), (ConvertTo-Json -InputObject $index.ToArray() -Depth 6), $utf8)
    Copy-Item -LiteralPath (Join-Path $supplements 'rust.json') -Destination $work
    Copy-Item -LiteralPath (Join-Path $root 'THIRD-PARTY-NOTICES.md') -Destination $work
    [IO.Directory]::Move($work, $destination)
    Write-Output "Collected notices for $($index.Count) components. Review index.json before distribution."
} finally {
    if (Test-Path -LiteralPath $work) { Remove-Item -LiteralPath $work -Recurse -Force }
}
