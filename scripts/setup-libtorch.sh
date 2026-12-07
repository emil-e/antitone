#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cache=.cache/native-deps
pins=native/libtorch/pins.txt
version=$(awk -F= '$1=="version"{print $2}' "$pins")
url=$(awk -F= '$1=="macos_url"{print $2}' "$pins")
hash=$(awk -F= '$1=="macos_sha256"{print $2}' "$pins")
archive="$cache/${url##*/}"
prefix="$cache/libtorch-$version"
mkdir -p "$cache"
stage=$(mktemp -d "$cache/.libtorch.XXXXXX")
trap 'rm -rf "$stage"' EXIT
if [ ! -f "$archive" ]; then
    curl -fL "$url" -o "$stage/archive"
    printf '%s  %s\n' "$hash" "$stage/archive" | shasum -a 256 -c -
    mv "$stage/archive" "$archive"
fi
printf '%s  %s\n' "$hash" "$archive" | shasum -a 256 -c -
omp=$(awk -F= '$1=="version"{print $2}' native/openmp/pins.txt)
# LibTorch imports @loader_path/libomp.dylib; RAW and inference must use one runtime.
link_openmp() { ln -sfn "../../openmp-$omp-install/lib/libomp.dylib" "$1/lib/libomp.dylib"; }
if [ -f "$prefix/archive-sha256" ] && [ "$(cat "$prefix/archive-sha256")" = "$hash" ]; then link_openmp "$prefix"; exit 0; fi
# Use headers and C++ libraries from the pinned wheel; no Python installation or process.
unzip -q "$archive" 'torch/include/*' 'torch/lib/libtorch.dylib' 'torch/lib/libtorch_cpu.dylib' 'torch/lib/libc10.dylib' 'torch/share/cmake/*' 'torch-*.dist-info/licenses/*' -d "$stage"
mv "$stage"/torch-*.dist-info/licenses "$stage/torch/licenses"
printf '%s\n' "$hash" >"$stage/torch/archive-sha256"
link_openmp "$stage/torch"
mv "$stage/torch" "$prefix"
