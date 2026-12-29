#Requires -Version 5.1
param(
    [ValidateSet('arm64', 'x64')]
    [string]$Arch = $(if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'arm64' } else { 'x64' }),
    [ValidateSet('arm64', 'x64')]
    [string]$HostArch = $(if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'arm64' } else { 'x64' })
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

. (Join-Path $PSScriptRoot 'windows-native.ps1')
$root = Split-Path -Parent $PSScriptRoot
$cache = Join-Path $root '.cache/native-deps'
$archive = Join-Path $cache 'LibRaw-0.22.3.tar.gz'
$pin = Get-Content -Raw (Join-Path $root 'crates/raw/native/libraw/source.txt') | ConvertFrom-StringData
$directory = "LibRaw-0.22.3-$($pin.sha256.Substring(0, 12))-rawspeed-llvm-$Arch"
$source = Join-Path $cache $directory

Get-PinnedNativeSource -Archive $archive -Url $pin.url `
    -Sha256 $pin.sha256 -Destination $source -Marker 'Makefile.msvc'

$tools = Get-NativeWindowsTools -Root $root -Arch $Arch -HostArch $HostArch
& (Join-Path $PSScriptRoot 'build-rawspeed.ps1') -Arch $Arch -HostArch $HostArch
$pins = Get-Content -Raw (Join-Path $root 'crates/raw/native/rawspeed/pins.txt') | ConvertFrom-StringData
$omp = Get-Content -Raw (Join-Path $root 'native/openmp/pins.txt') | ConvertFrom-StringData
$openmp = Join-Path $cache "openmp-$($omp.version)-windows-$Arch-install"
$rawspeed = Join-Path $cache "rawspeed-$($pins.revision.Substring(0,12))-windows-$Arch"
$clangBin = Split-Path -Parent $tools.Clang
Push-Location $source
try {
    $environment = @(
        "set `"PATH=$openmp/bin;$clangBin;%PATH%`"",
        "set `"INCLUDE=$openmp/include;$root/crates/raw/native/rawspeed;$rawspeed/include;$rawspeed/include/rawspeed;%INCLUDE%`"",
        "set `"LIB=$openmp/lib;$rawspeed/lib;%LIB%`""
    ) -join ' && '
    $target = "--target=$($tools.Target)"
    $build = "nmake /f Makefile.msvc CC=clang-cl `"COPT_OPT=/clang:-fopenmp $target /DUSE_RAWSPEED3`" lib\libraw_static.lib"
    $adapter = "clang-cl /nologo /std:c++20 /EHsc /MD /O2 /clang:-fopenmp $target /c `"$root/crates/raw/native/rawspeed/adapter.cpp`" /Foobject\rawspeed_adapter.obj"
    Invoke-NativeWindowsCommand $tools "$environment && $build && $adapter"
    $testSource = "$root/crates/raw/native/rawspeed/adoption_tests.cpp"
    $test = @(
        "clang-cl /nologo /std:c++17 /EHsc /MD /O1 /clang:-fopenmp $target",
        "/DWIN32 /DLIBRAW_NODLL /I. `"$testSource`" object\rawspeed_adapter.obj",
        "lib\libraw_static.lib rawspeed.lib pugixml.lib libomp.lib",
        "/Foobject\ /Felib\rawspeed_adoption.exe"
    ) -join ' '
    Invoke-NativeWindowsCommand $tools "$environment && $test && lib\rawspeed_adoption.exe `"$root/tests/fixtures/raw/patches.dng`""
} finally {
    Pop-Location
}
$library = Join-Path $source 'lib/libraw_static.lib'
if (-not (Test-Path $library)) { throw "LibRaw did not produce $library" }
Set-Content -Encoding Ascii -Path (Join-Path $source 'antitone-features.txt') -Value "rawspeed3;llvm-openmp-$($omp.version)"
Write-Host "LibRaw built: $library"
