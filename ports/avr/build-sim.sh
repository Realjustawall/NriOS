#!/usr/bin/env sh
set -eu
cd "$(dirname "$0")/../.."
mkdir -p build/avr
if [ -n "${SIMAVR_PREFIX:-}" ]; then
    "${HOST_CC:-cc}" -std=c17 -O2 -Wall -Wextra -Werror \
      -I"$SIMAVR_PREFIX/include" ports/avr/sim.c \
      -L"$SIMAVR_PREFIX/lib/x86_64-linux-gnu" -Wl,-rpath,"$SIMAVR_PREFIX/lib/x86_64-linux-gnu" \
      -lsimavr -o build/avr/sim-nrios
else
    "${HOST_CC:-cc}" -std=c17 -O2 -Wall -Wextra -Werror \
      ports/avr/sim.c -lsimavr -o build/avr/sim-nrios
fi
