#!/usr/bin/env bash
# Builds LLVM's pinned OpenMP runtime into PREFIX for the Intel macOS build.
# Homebrew has no Intel bottles, so installing its libomp there compiles the
# newest CMake first, for half an hour, even when the runner already has one.
# This uses the CMake on PATH. Extra arguments go to CMake.
#
# Usage: scripts/build_libomp.sh PREFIX [CMAKE_ARG...]
set -euo pipefail

LLVM_VERSION=22.1.8
LLVM_ARCHIVE_SHA256=922f1817a0df7b1489272d18134ee0087a8b068828f87ac63b9861b1a9965888

prefix="${1:?usage: scripts/build_libomp.sh PREFIX [CMAKE_ARG...]}"
shift

repository_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

source="llvm-project-$LLVM_VERSION.src"
python3 "$repository_root/scripts/bootstrap_download.py" \
  "https://github.com/llvm/llvm-project/releases/download/llvmorg-$LLVM_VERSION/$source.tar.xz" \
  "$work/llvm.tar.xz" "$LLVM_ARCHIVE_SHA256"
# The runtime needs only these folders of the LLVM source.
tar -xJf "$work/llvm.tar.xz" -C "$work" \
  "$source/cmake" "$source/llvm/cmake" "$source/openmp" "$source/runtimes" \
  "$source/third-party"

# The absolute install name lets dylibbundler and LibRaw's configure checks find
# the library without an rpath, like Lensfun's.
jobs="$(nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo 2)"
cmake -S "$work/$source/runtimes" -B "$work/build" \
  -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_INSTALL_PREFIX="$prefix" \
  -DCMAKE_INSTALL_LIBDIR=lib \
  -DCMAKE_INSTALL_NAME_DIR="$prefix/lib" \
  -DLLVM_ENABLE_RUNTIMES=openmp \
  -DLLVM_INCLUDE_TESTS=OFF \
  -DLIBOMP_INSTALL_ALIASES=OFF \
  -DOPENMP_ENABLE_OMPT_TOOLS=OFF \
  "$@"
cmake --build "$work/build" --parallel "$jobs"
cmake --install "$work/build"

echo "Installed LLVM OpenMP $LLVM_VERSION into $prefix"
