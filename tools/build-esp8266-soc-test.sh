#!/usr/bin/env sh
# Build the optional test driver against a separately acquired emulator.
set -eu
[ "$#" -eq 1 ] || { echo "usage: $0 /path/to/BekenEmulator" >&2; exit 2; }
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$1"
want=29a723f002ef8646ab3a8916be56d1f2ee659fd9
[ "$(git rev-parse HEAD)" = "$want" ] &&
git diff --quiet HEAD -- || {
    echo 'Use a clean BekenEmulator checkout at the supported commit.' >&2
    exit 2
}
jobs="${JOBS:-4}"
# This upstream runner needs the standard printf declarations explicitly
# included on this Linux toolchain. Do not patch any emulator source.
make -j"$jobs" BUILD=build/nrios-lx106 \
    CXXFLAGS='-std=gnu++98 -O1 -Isrc -Itests -include cstdio' ESPTEST=build/nrios-lx106/esp_firmware build/nrios-lx106/esp_firmware
mkdir -p "$root/build/esp8266-probe"
# The pinned checkout controls these object basenames; they contain no spaces.
# shellcheck disable=SC2046
"${CXX:-c++}" -std=gnu++98 -O1 -Isrc "$root/tests/fixtures/lx106/soc.cpp" \
    $(find build/nrios-lx106/src -type f -name '*.o' -print | sort) -pthread \
    -o "$root/build/esp8266-probe/soc-runner"
