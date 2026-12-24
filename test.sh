#!/bin/sh
# Recompile the public jsmolka/gba-tests ROMs and check that each one displays "All tests passed",
# both with the recompiled code and with the fallback interpreter.
set -e
cd "$(dirname "$0")"
cargo test --release --quiet
(cd server && cargo test --release --quiet)
cargo build --release --quiet
mkdir -p target/roms
rm -f target/roms/*/shot.ppm target/roms/failed
for t in arm/arm thumb/thumb memory/memory bios/bios unsafe/unsafe nes/nes save/sram save/flash64 save/flash128; do (
    n=$(basename $t); rom=target/roms/$n.gba; out=target/roms/$n
    [ -f $rom ] || curl -sSfL -o $rom https://raw.githubusercontent.com/jsmolka/gba-tests/master/$t.gba
    CARGO_BUILD_JOBS=2 ./target/release/recomp $rom $out > /dev/null
    cd $out
    for mode in "" --interp; do
        ./$n --headless 120 shot.ppm $mode > /dev/null 2>&1
        echo "cac7fc52f7b70a84715261c6975a544dc5e3a912  shot.ppm" | sha1sum -c --quiet && echo "ok   $n $mode" || { echo "FAIL $n $mode"; touch ../failed; }
    done
) & done
wait
[ "$(find target/roms -name shot.ppm | wc -l)" = 9 ] && [ ! -e target/roms/failed ] || { rm -f target/roms/failed; exit 1; }
