#Requires -Version 5.1
<#
.SYNOPSIS
Smoke-test a trusted WepeLocal release ZIP on an interactive Windows desktop.
.EXAMPLE
.\scripts\test-package.ps1 -Zip .\dist\WepeLocal.zip
.NOTES
Use the matching source checkout for manifests/runtime-manifest.json. This runs
native executables from the ZIP; it does not authenticate the ZIP itself.
#>
[CmdletBinding()]
param([Parameter(Mandatory)][ValidateNotNullOrEmpty()][string]$Zip, [switch]$OnlineSetup)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT') { throw 'Windows is required.' }
Add-Type -AssemblyName System.IO.Compression.FileSystem
Add-Type -AssemblyName System.Net.Http

function New-PrivateRoot {
    $base = [Environment]::GetFolderPath('LocalApplicationData')
    if ($base -notmatch '^[A-Za-z]:\\' -or [IO.DriveInfo]::new($base).DriveType -ne 'Fixed') {
        throw 'LocalAppData must be on a local fixed drive.'
    }
    for ($dir = [IO.DirectoryInfo]::new($base); $null -ne $dir; $dir = $dir.Parent) {
        if (!$dir.Exists -or ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Expected an existing LocalAppData path without reparse points.'
        }
    }
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User
    $acl = [Security.AccessControl.DirectorySecurity]::new()
    $acl.SetAccessRuleProtection($true, $false)
    $acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new(
        $sid, 'FullControl', 'ContainerInherit, ObjectInherit', 'None', 'Allow'))
    $dir = [IO.DirectoryInfo]::new((Join-Path $base ('wpl-' + [guid]::NewGuid().ToString('N'))))
    if (Test-Path -LiteralPath $dir.FullName) { throw 'Test root already exists.' }
    if ($PSVersionTable.PSEdition -eq 'Core') {
        [IO.FileSystemAclExtensions]::Create($dir, $acl)
    } else {
        $dir.Create($acl)
    }
    return $dir.FullName
}

function Expand-Package($Path, $Destination) {
    $archive = [IO.Compression.ZipFile]::OpenRead($Path)
    try {
        $total = 0L
        foreach ($entry in $archive.Entries) {
            $name = $entry.FullName.Replace('\', '/')
            $total += $entry.Length
            if ($total -gt 2GB -or $name -cnotmatch '^WepeLocal/' -or
                $name -match '[:<>"|?*\x00-\x1f]|//|[. ](/|$)|/(con|prn|aux|nul|com[1-9]|lpt[1-9])(\.|/|$)') {
                throw 'Invalid package path, layout or expanded size.'
            }
            $target = Join-Path $Destination $name
            if ($name.EndsWith('/')) { continue }
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($target))
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $target, $false)
        }
    } finally { $archive.Dispose() }
}

function Start-Shipped($Name, $Arguments = '') {
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = Join-Path $package $Name
    $info.WorkingDirectory = $package
    $info.Arguments = '--data-root "' + $data + '" ' + $Arguments
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.EnvironmentVariables['PATH'] = Join-Path $env:SystemRoot 'System32'
    $info.EnvironmentVariables['LOCALAPPDATA'] = $root
    $info.EnvironmentVariables['TEMP'] = $scratch
    $info.EnvironmentVariables['TMP'] = $scratch
    return [Diagnostics.Process]::Start($info)
}

function Close-OwnedProcess($Process) {
    try {
        if (!$Process.HasExited) {
            $Process.Kill()
            if (!$Process.WaitForExit(10000)) { throw 'Owned process failed to exit.' }
        }
    } finally { $Process.Dispose() }
}

function Invoke-Cli($Command, [int]$Seconds = 120, [switch]$Create) {
    $operation = $Command.Split(' ')[0]
    $proc = Start-Shipped 'wepelocal-cli.exe' $Command
    try {
        $output = $proc.StandardOutput.ReadToEndAsync()
        $discard = $proc.StandardError.BaseStream.CopyToAsync([IO.Stream]::Null)
        if ($Create) {
            $bytes = [byte[]]::new(24)
            $rng = [Security.Cryptography.RandomNumberGenerator]::Create()
            try {
                $rng.GetBytes($bytes)
                $proc.StandardInput.WriteLine([Convert]::ToBase64String($bytes))
            } finally {
                $rng.Dispose()
                [Array]::Clear($bytes, 0, $bytes.Length)
            }
        }
        $proc.StandardInput.Close()
        if (!$proc.WaitForExit($Seconds * 1000)) { throw "CLI $operation timed out." }
        if ($proc.ExitCode -ne 0) { throw "CLI $operation failed (exit $($proc.ExitCode))." }
        if (!$output.Wait(5000)) { throw 'CLI output timed out.' }
        return $output.Result
    } finally { Close-OwnedProcess $proc }
}

function Get-SiteUri($Slug, $State) {
    $status = Invoke-Cli "status $Slug" 30
    if ($status -notmatch "\A$Slug\s+(http://$Slug\.localhost(?::\d+)?)\s+$State\s*\z") {
        throw "Expected $Slug to be $State with its own local URL."
    }
    return [uri]$Matches[1]
}

function Test-Http($Site, $Slug) {
    $handler = [Net.Http.HttpClientHandler]::new()
    $handler.UseProxy = $false
    $handler.AllowAutoRedirect = $false
    $client = [Net.Http.HttpClient]::new($handler)
    try {
        $client.Timeout = [TimeSpan]::FromSeconds(30)
        $client.MaxResponseContentBufferSize = 4MB
        $client.DefaultRequestHeaders.Host = $Site.Authority
        foreach ($path in '/', '/wp-admin/', '/wp-login.php') {
            $response = $client.GetAsync("http://127.0.0.1:$($Site.Port)$path").GetAwaiter().GetResult()
            try {
                $code = [int]$response.StatusCode
                if ($path -eq '/wp-admin/') {
                    $location = [uri]::new($Site, $response.Headers.Location)
                    if ($code -notin 301,302,303,307,308 -or $location.GetLeftPart('Path') -ne "${Site}wp-login.php") {
                        throw 'WP Admin did not redirect to the local login page.'
                    }
                } else {
                    $html = $response.Content.ReadAsStringAsync().GetAwaiter().GetResult()
                    $marker = if ($path -eq '/') { $Slug } else { 'id="loginform"' }
                    if ($code -ne 200 -or !$html.Contains($marker)) { throw "Unexpected WordPress response for $path." }
                }
            } finally { $response.Dispose() }
        }
    } finally { $client.Dispose() }
}

function Test-Desktop {
    $app = Start-Shipped 'wepelocal.exe'
    try {
        $outDrain = $app.StandardOutput.BaseStream.CopyToAsync([IO.Stream]::Null)
        $errDrain = $app.StandardError.BaseStream.CopyToAsync([IO.Stream]::Null)
        $app.StandardInput.Close()
        $timer = [Diagnostics.Stopwatch]::StartNew()
        do {
            if ($app.WaitForExit(250)) { throw 'Desktop exited before showing a window.' }
            $app.Refresh()
            if ($timer.Elapsed.TotalSeconds -gt 60) { throw 'Desktop window timed out.' }
        } until ($app.MainWindowHandle -ne [IntPtr]::Zero)
        do {
            [void]$app.CloseMainWindow()
            if ($app.WaitForExit(1000)) { break }
            if ($timer.Elapsed.TotalSeconds -gt 90) { throw 'Desktop close timed out.' }
        } while ($true)
        if ($app.ExitCode -ne 0) { throw 'Desktop exited unsuccessfully.' }
    } finally { Close-OwnedProcess $app }
}

$archivePath = (Get-Item -LiteralPath $Zip -Force).FullName
$checksums = Join-Path ([IO.Path]::GetDirectoryName($archivePath)) 'SHA256SUMS.txt'
$digest = (Get-FileHash -LiteralPath $archivePath -Algorithm SHA256).Hash.ToLowerInvariant()
if ((Get-Content -LiteralPath $checksums -Raw).Trim() -cne "$digest  $([IO.Path]::GetFileName($archivePath))") {
    throw 'The ZIP does not match SHA256SUMS.txt.'
}
$manifest = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '..\manifests\runtime-manifest.json') | ConvertFrom-Json
$root = New-PrivateRoot
$supervisor = $null
try {
    Write-Host 'Extracting package and verifying its contents...'
    $package = Join-Path $root 'WepeLocal'
    $data = Join-Path $root 'data'
    $scratch = Join-Path $root 'tmp'
    $cache = Join-Path $data 'cache\downloads'
    [void][IO.Directory]::CreateDirectory($scratch)
    [void][IO.Directory]::CreateDirectory($cache)
    Expand-Package $archivePath $root
    foreach ($exe in 'wepelocal.exe','wepelocal-cli.exe','wepelocal-supervisor.exe') {
        if (![IO.File]::Exists((Join-Path $package $exe))) { throw "Missing $exe." }
    }
    foreach ($file in 'LICENSE','THIRD-PARTY-NOTICES.txt','licenses\index.json','resources\runtime-manifest.json','README.txt') {
        if ((Get-Item -LiteralPath (Join-Path $package $file)).Length -eq 0) { throw "Empty required file: $file" }
    }
    foreach ($file in 'LICENSE','manifests\runtime-manifest.json') {
        $bundled = if ($file -eq 'LICENSE') { 'LICENSE' } else { 'resources\runtime-manifest.json' }
        $original = Join-Path (Split-Path -Parent $PSScriptRoot) $file
        if ((Get-FileHash -LiteralPath $original).Hash -ne (Get-FileHash -LiteralPath (Join-Path $package $bundled)).Hash) {
            throw "Package does not match checkout: $file"
        }
    }
    if ($OnlineSetup) {
        if ((Test-Path (Join-Path $package 'resources\packages')) -or
            (Test-Path (Join-Path $package 'resources\crt')) -or
            (Get-ChildItem -LiteralPath $package -Recurse -File -Filter '*.dll')) {
            throw 'Unexpected bundled runtime in online setup ZIP.'
        }
        $null = Invoke-Cli 'fetch-runtime wp-cli' 360
        $null = Invoke-Cli 'install-runtime adminer' 360
    } else {
        $appCrt = Join-Path $package 'vcruntime140.dll'
        $runtimeCrt = Join-Path $package 'resources\crt\vcruntime140.dll'
        if ((Get-FileHash -LiteralPath $appCrt).Hash -ne (Get-FileHash -LiteralPath $runtimeCrt).Hash -or
            (Get-AuthenticodeSignature -LiteralPath $appCrt).Status -ne 'Valid') {
            throw 'Invalid app-local Visual C++ runtime.'
        }
        foreach ($artifact in $manifest.artifacts) {
            $file = [IO.Path]::GetFileName(([uri]$artifact.url).AbsolutePath)
            $source = Join-Path $package "resources\packages\$file"
            $null = Invoke-Cli "verify-runtime $($artifact.id) `"$source`""
        }

    }
    $probeDir = if ($OnlineSetup) { $cache } else { Join-Path $package 'resources\packages' }
    $probe = Join-Path $probeDir ([IO.Path]::GetFileName(([uri]($manifest.artifacts | Where-Object id -eq 'wp-cli').url).AbsolutePath))
    $stream = [IO.File]::Open($probe, 'Open', 'ReadWrite', 'None')
    try {
        $first = $stream.ReadByte()
        $stream.Position = 0
        $stream.WriteByte($first -bxor 1)
    } finally { $stream.Dispose() }
    $rejected = $false
    try { $null = Invoke-Cli 'fetch-runtime wp-cli' 15 }
    catch {
        if ($_.Exception.Message -notmatch '^CLI fetch-runtime failed \(exit 1\)') { throw }
        $rejected = $true
    }
    if (!$rejected) { throw 'Corrupt bundled package was accepted.' }
    $stream = [IO.File]::OpenWrite($probe)
    try { $stream.WriteByte($first) } finally { $stream.Dispose() }
    $null = Invoke-Cli 'fetch-runtime wp-cli' 15
    if (!$OnlineSetup -and (Get-ChildItem -LiteralPath $cache -File)) { throw 'Unexpected runtime download.' }
    Write-Host 'Starting the packaged supervisor from a path with spaces and Unicode...'
    $moved = Join-Path $root ('Moved ' + [char]0x65E5 + [char]0x672C + ' WepeLocal')
    [IO.Directory]::Move($package, $moved)
    $package = $moved
    $supervisor = Start-Shipped 'wepelocal-supervisor.exe'
    $stdout = $supervisor.StandardOutput.BaseStream.CopyToAsync([IO.Stream]::Null)
    $stderr = $supervisor.StandardError.BaseStream.CopyToAsync([IO.Stream]::Null)
    $supervisor.StandardInput.Close()
    $ready = [Diagnostics.Stopwatch]::StartNew()
    do {
        if ($supervisor.WaitForExit(250)) { throw 'Supervisor exited during startup.' }
        try { $null = Invoke-Cli 'supervisor-ping' 5; break }
        catch { if ($ready.Elapsed.TotalSeconds -ge 20) { throw 'Supervisor readiness timed out.' } }
    } while ($true)

    $slugs = 'smoke-one','smoke-two'
    foreach ($slug in $slugs) {
        $download = if ($OnlineSetup -and $slug -eq 'smoke-one') { ' --download' } else { '' }
        Write-Host "Creating $slug (downloads enabled: $([bool]$download))..."
        $null = Invoke-Cli "create $slug --user smokeadmin --email smoke@example.test$download" 1200 -Create
    }
    foreach ($slug in $slugs) {
        Write-Host "Checking $slug, WP Admin and login..."
        Test-Http (Get-SiteUri $slug Online) $slug
    }
    $null = Invoke-Cli 'stop smoke-one'
    $null = Get-SiteUri smoke-one Stopped
    Test-Http (Get-SiteUri smoke-two Online) smoke-two
    $null = Invoke-Cli 'start smoke-one' 300
    Test-Http (Get-SiteUri smoke-one Online) smoke-one
    $null = Invoke-Cli 'stop-all'
    foreach ($slug in $slugs) { $null = Get-SiteUri $slug Stopped }
    if (!$supervisor.WaitForExit(60000) -or $supervisor.ExitCode -ne 0) { throw 'Supervisor did not stop before relocation.' }
    $supervisor.Dispose()
    $supervisor = $null
    & "$PSScriptRoot\audit-dll.ps1" -Package $package -Runtime (Join-Path $data 'runtime') -SystemCrt:$OnlineSetup
    $second = Join-Path $root 'Relocated WepeLocal'
    [IO.Directory]::Move($package, $second)
    $package = $second
    $supervisor = Start-Shipped 'wepelocal-supervisor.exe'
    $supervisor.StandardInput.Close()
    $ready.Restart()
    do {
        if ($supervisor.WaitForExit(250)) { throw 'Relocated supervisor exited.' }
        try { $null = Invoke-Cli 'supervisor-ping' 5; break }
        catch { if ($ready.Elapsed.TotalSeconds -ge 20) { throw 'Relocated supervisor timed out.' } }
    } while ($true)
    $null = Get-SiteUri smoke-two Stopped
    $null = Invoke-Cli 'start smoke-one' 300
    Test-Http (Get-SiteUri smoke-one Online) smoke-one
    $null = Invoke-Cli 'stop-all'
    Write-Host 'SKIP Adminer HTTP: CLI has no open-session command. Artifact verified.'
    Write-Host 'Checking desktop window and normal close...'
    Test-Desktop
    if (!$supervisor.WaitForExit(60000) -or $supervisor.ExitCode -ne 0) { throw 'Supervisor did not exit cleanly.' }
} finally {
    if ($null -ne $supervisor) {
        try {
            if (!$supervisor.HasExited) {
                try { $null = Invoke-Cli 'stop-all' 90 } catch { Write-Warning 'Graceful stop failed.' }
                [void]$supervisor.WaitForExit(30000)
            }
        } finally { Close-OwnedProcess $supervisor }
    }
    [IO.Directory]::Delete($root, $true)
}
Write-Host 'PASS: Windows package smoke test.'
