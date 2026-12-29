#Requires -Version 5.1
# Produce a portable Windows ZIP: the editor, the Visual C++ runtime it needs app-locally,
# and the notices that travel with the native and Rust components.
#
# The result is a local test artifact, not a declaration of release clearance; NOTICE.md owns
# what the packaged notices mean and what remains unresolved.
param(
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$root = Split-Path -Parent $PSScriptRoot
$dist = Join-Path $root '.cache/dist'
$stage = Join-Path $dist 'Antitone-windows-x64'
$archive = Join-Path $dist 'Antitone-windows-x64.zip'
$pluginTool = Join-Path $PSScriptRoot 'lightroom_package.py'

function Assert-PortableApplication {
    param([string]$Directory, [string]$Version)
    Push-Location -LiteralPath $Directory
    $originalPath = $env:PATH
    $originalEncoding = [Console]::OutputEncoding
    $originalInferenceCpu = $env:ANTITONE_INFERENCE_CPU
    try {
        $env:ANTITONE_INFERENCE_CPU = '1'
        $env:PATH = "$env:SystemRoot\System32;$env:SystemRoot"
        [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
        # Windows PowerShell waits for GUI executables and captures stdout only in a pipeline.
        $smoke = @(& '.\antitone.exe' --version | ForEach-Object { $_ })
        if ($LASTEXITCODE -ne 0 -or $smoke.Count -ne 1 -or $smoke[0] -ne "Antitone $Version") {
            throw "Packaged executable failed version check: '$smoke' (exit $LASTEXITCODE)"
        }
        $protocol = @(& '.\antitone.exe' --lightroom-protocol-version | ForEach-Object { $_ })
        if ($LASTEXITCODE -ne 0 -or $protocol.Count -ne 1 -or $protocol[0] -notmatch '^[0-9]+$') {
            throw "Packaged executable failed Lightroom protocol check: '$protocol' (exit $LASTEXITCODE)"
        }
        foreach ($flag in @('--check-photo-analysis-runtime', '--check-dust-runtime')) {
            $result = @(& '.\antitone.exe' $flag | ForEach-Object { $_ })
            if ($LASTEXITCODE -ne 0 -or $result.Count -ne 1 -or $result[0] -ne 'Burn Flex') {
                throw "Packaged inference failed for ${flag}: '$result' (exit $LASTEXITCODE)"
            }
        }
    } finally {
        [Console]::OutputEncoding = $originalEncoding
        $env:PATH = $originalPath
        $env:ANTITONE_INFERENCE_CPU = $originalInferenceCpu
        Pop-Location
    }
    & python $pluginTool $Directory $Version --verify-protocol $protocol[0]
    if ($LASTEXITCODE -ne 0) { throw "Invalid Lightroom plug-in in $Directory" }
}

if (-not $SkipBuild) {
    Push-Location $root
    try {
        & cargo build --locked --release --package antitone-editor --bin antitone
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }
    } finally {
        Pop-Location
    }
}

$binary = Join-Path $root 'target/release/antitone.exe'
if (-not (Test-Path $binary)) { throw "Missing $binary; run without -SkipBuild first." }
$versionLines = @(& $binary --version | ForEach-Object { $_ })
if ($LASTEXITCODE -ne 0 -or $versionLines.Count -ne 1 -or -not $versionLines[0]) {
    throw "Built executable failed version check: '$versionLines' (exit $LASTEXITCODE)"
}
if ($versionLines[0] -cmatch '^Antitone (.+)$') {
    $version = $Matches[1]
} else {
    throw "Unexpected application version: '$versionLines'"
}

if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force $stage | Out-Null

Copy-Item $binary $stage
& python $pluginTool $stage $version
if ($LASTEXITCODE -ne 0) { throw 'Could not package Lightroom plug-in' }

# App-local deployment of the runtime the binary imports; no installer is required.
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
if (-not (Test-Path $vswhere)) { throw 'vswhere.exe is required to locate the Visual C++ runtime.' }
$installation = & $vswhere -latest -products * -property installationPath | Select-Object -First 1
if (-not $installation) { throw 'No Visual Studio installation found for the runtime files.' }
. (Join-Path $PSScriptRoot 'windows-runtime.ps1')
$redistributables = @(Get-VcRuntimeFiles -RedistRoot (Join-Path $installation 'VC/Redist/MSVC'))
Copy-Item -LiteralPath $redistributables -Destination $stage

$omp = Get-Content -Raw (Join-Path $root 'native/openmp/pins.txt') | ConvertFrom-StringData
$openmp = Join-Path $root ".cache/native-deps/openmp-$($omp.version)-windows-x64-install"
Copy-Item -LiteralPath (Get-LlvmOpenMPRuntime -Prefix $openmp) -Destination $stage
$devcmd = Join-Path $installation 'Common7/Tools/VsDevCmd.bat'
$imageInfo = & cmd.exe /d /c "call `"$devcmd`" -arch=x64 -host_arch=x64 >nul && dumpbin /headers /dependents `"$binary`""
if ($LASTEXITCODE -ne 0) { throw 'Could not inspect the production executable.' }
if (-not ($imageInfo -match '^\s*2\s+subsystem\s+\(Windows GUI\)')) {
    throw 'Antitone must use the Windows GUI subsystem to launch without a console window.'
}
Assert-LlvmOpenMPImports -Lines $imageInfo

# Notices travel with the package; NOTICE.md explains their scope.
$notices = Join-Path $stage 'Licenses'
$dinoNotices = Join-Path $notices 'DINOv2'
New-Item -ItemType Directory -Force $dinoNotices | Out-Null
Copy-Item -LiteralPath (Join-Path $root 'crates/dinov2/DINOv2-LICENSE') -Destination $dinoNotices
& python (Join-Path $PSScriptRoot 'rust_notices.py') x86_64-pc-windows-msvc $notices
if ($LASTEXITCODE -ne 0) { throw 'Could not inventory production Rust licenses' }
foreach ($path in @(
    'LICENSE',
    'NOTICE.md',
    'assets/fonts/OFL.txt',
    'assets/ocio/LICENSE-OpenColorIO.txt'
)) {
    Copy-Item -LiteralPath (Join-Path $root $path) -Destination $notices
}
& python (Join-Path $PSScriptRoot 'dng_notices.py') (Join-Path $notices 'DNG-SDK')
if ($LASTEXITCODE -ne 0) { throw 'Could not collect DNG SDK notices' }
$rawSource = if ($env:LIBRAW_SOURCE) {
    $env:LIBRAW_SOURCE
} else {
    $pin = Get-Content -Raw (Join-Path $root 'crates/raw/native/libraw/source.txt') | ConvertFrom-StringData
    Join-Path $root ".cache/native-deps/LibRaw-0.22.3-$($pin.sha256.Substring(0, 12))-rawspeed-llvm-x64"
}
$rawNotices = Join-Path $notices 'LibRaw'
New-Item -ItemType Directory -Force $rawNotices | Out-Null
foreach ($name in @('COPYRIGHT', 'LICENSE.LGPL', 'LICENSE.CDDL')) {
    Copy-Item (Join-Path $rawSource $name) (Join-Path $rawNotices $name)
}
$rs = Get-Content -Raw (Join-Path $root 'crates/raw/native/rawspeed/pins.txt') | ConvertFrom-StringData
$rawspeed = Join-Path $root ".cache/native-deps/rawspeed-$($rs.revision.Substring(0, 12))-windows-x64"
$rsNotices = Join-Path $notices 'RawSpeed'
$ompNotices = Join-Path $notices 'OpenMP'
New-Item -ItemType Directory -Force $rsNotices, $ompNotices | Out-Null
foreach ($name in @('RawSpeed-LGPL.txt', 'RawSpeed-credits.txt', 'cameras.xml', 'pugixml.txt')) {
    Copy-Item (Join-Path $rawspeed "share/licenses/$name") (Join-Path $rsNotices $name)
}
$demosaicNotices = Join-Path $notices 'Demosaic'
New-Item -ItemType Directory -Force $demosaicNotices | Out-Null
$demosaicManifest = 'crates/raw/native/dht/SOURCES.txt'
$demosaicSources = @($demosaicManifest) + @(Get-Content -LiteralPath (Join-Path $root $demosaicManifest))
foreach ($path in $demosaicSources) {
    Copy-Item -LiteralPath (Join-Path $root $path) -Destination $demosaicNotices
}
Copy-Item (Join-Path $root 'crates/raw/native/rawspeed/pins.txt') $rsNotices
Copy-Item (Join-Path $openmp 'share/licenses/LLVM-OpenMP.txt') $ompNotices
$spektrafilm = Join-Path $notices 'spektrafilm'
New-Item -ItemType Directory -Force $spektrafilm | Out-Null
foreach ($name in @('LICENSE-code.txt', 'LICENSE-data.txt', 'NOTICE-Academy-APD.txt', 'CHANGELOG.txt', 'provenance.json')) {
    Copy-Item (Join-Path $root "assets/spektrafilm/$name") (Join-Path $spektrafilm $name)
}
$formation = Join-Path $notices 'formation'
New-Item -ItemType Directory -Force $formation | Out-Null
Copy-Item (Join-Path $root 'assets/formation/provenance.json') $formation
$papers = Join-Path $notices 'papers'
$monochrome = Join-Path $notices 'monochrome'
New-Item -ItemType Directory -Force $papers, $monochrome | Out-Null
Copy-Item (Join-Path $root 'assets/papers/README.md') (Join-Path $papers 'README.md')
$provenancePath = Join-Path $root 'assets/monochrome/provenance.json'
Copy-Item $provenancePath (Join-Path $monochrome 'provenance.json')
$provenance = Get-Content -Raw $provenancePath | ConvertFrom-Json
foreach ($path in $provenance.inputs.PSObject.Properties.Name) {
    if (($path.StartsWith('assets/papers/') -or $path.StartsWith('assets/negatives/')) -and $path.EndsWith('/source.json')) {
        $target = Join-Path $notices $path.Substring('assets/'.Length)
        New-Item -ItemType Directory -Force (Split-Path -Parent $target) | Out-Null
        Copy-Item (Join-Path $root $path) $target
    }
}
$licenses = Join-Path $root 'licenses'
if (Test-Path $licenses) {
    Copy-Item $licenses $notices -Recurse
}

@"
Antitone $version — portable Windows build

Run antitone.exe. No installation or VC++ redistributable installation is required; the
runtime DLLs beside the executable satisfy its imports and the editor presents through Vulkan.

Requires a Vulkan-capable GPU driver (current NVIDIA, AMD or Intel drivers). Sources are opened
read-only and projects are plain files.

Licensing and component notices: see Licenses/.
"@ | Set-Content (Join-Path $stage 'README.txt') -Encoding UTF8

# Archive and hash the staged files before executing them, so those reads do not
# compete with file handles opened in response to launching the staged executable.
if (Test-Path $archive) { Remove-Item -Force $archive }
Compress-Archive -Path $stage -DestinationPath $archive -CompressionLevel Optimal

# Exercise the archived package under a fresh path, not just the staging directory.
$relocated = Join-Path $dist ('relocated package ' + [guid]::NewGuid().ToString('N'))
try {
    Expand-Archive -LiteralPath $archive -DestinationPath $relocated
    $unpacked = Join-Path $relocated 'Antitone-windows-x64'
    $files = @('antitone.exe', 'libomp.dll', 'Licenses/LICENSE', 'Licenses/NOTICE.md', 'Licenses/DINOv2/DINOv2-LICENSE', 'Licenses/rust-dependencies.json')
    $files += @(Get-ChildItem -LiteralPath (Join-Path $notices 'DNG-SDK') -Recurse -File | ForEach-Object {
        $_.FullName.Substring($stage.Length + 1)
    })
    $files += @($demosaicSources | ForEach-Object { Join-Path 'Licenses/Demosaic' (Split-Path -Leaf $_) })
    $files += @($redistributables | ForEach-Object { Split-Path -Leaf $_ })
    foreach ($name in $files) {
        $expected = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $stage $name)).Hash
        $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $unpacked $name)).Hash
        if ($expected -ne $actual) { throw "Archived file differs: $name" }
    }
    Assert-PortableApplication -Directory $stage -Version $version
    Assert-PortableApplication -Directory $unpacked -Version $version
} finally {
    if (Test-Path $relocated) { Remove-Item -Recurse -Force $relocated }
}

$hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $archive).Hash.ToLowerInvariant()
"$hash  $(Split-Path -Leaf $archive)" | Set-Content (Join-Path $dist 'SHA256SUMS') -Encoding ASCII
$size = [math]::Round((Get-Item $archive).Length / 1MB, 1)
Write-Host "Packaged Antitone $version -> $archive ($size MB)"
