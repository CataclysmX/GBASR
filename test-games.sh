#!/bin/bash
# Plays the beginning of real games from roms/ with every frame smoothed: none may crash, and the graphics card must
# draw the same points as the processor. Games that are not there are skipped. NO_VULKAN=1 on a computer without it.
cd "$(dirname "$0")" && cargo build --release --quiet --example any || exit 1
gpu=--vulkan; [ -z "$NO_VULKAN" ] || gpu=
tmp=$(mktemp -d); trap 'rm -r "$tmp"' EXIT
play() { # name of the ROM, keys, frames, width
    local rom log="$tmp/$2.$4"
    rom=$(find roms -name "$1" -print -quit)
    [ -n "$rom" ] || { echo "absent: $1"; return; }
    ROM=$rom ./target/release/examples/any --headless "$3" "$log.ppm" --width "$4" --smooth --every $gpu \
        --keys "$(cat "tools/keys/$2.txt")" > "$log" 2>&1 || { echo "FAIL (crash) $1: $(grep -m1 -A1 panicked "$log" | tail -1)"; return; }
    awk -v name="$1 ($4)" '/^vulkan: drawn/ { n++; bad += $3 > 0 } END { print (bad ? "FAIL (" bad " pictures differ)" : "ok") " " name ", " n + 0 " pictures compared" }' "$log"
}
{
play 'Mario Kart - Super Circuit (Europe).gba' mario-kart 3400 240 &
play 'Mario Kart - Super Circuit (Europe).gba' mario-kart 3400 382 &
play 'Crazy Taxi - Catch a Ride (Europe)*.gba' crazy-taxi 2400 382 & # 3D: generated pictures
play 'Carrera Power Slide (Europe)*.gba' carrera 1500 240 &
play '2 Games in 1 - Sonic Advance + Sonic Battle (Europe)*.gba' sonic-advance 3500 382 &
play 'Legend of Zelda, The - The Minish Cap (Europe)*.gba' minish-cap 9300 382 &
play 'Pokemon - Version Rouge Feu (F).gba' rouge-feu 7750 382 &
play 'Pokemon - Version Emeraude (France).gba' emeraude-saphir 9800 550 &
play 'Pokemon - Version Saphir (France) (Rev 1).gba' emeraude-saphir 9800 240 &
wait
} | tee "$tmp/results"
! grep -q FAIL "$tmp/results"
