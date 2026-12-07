#!/bin/sh
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"
CARGO="$HOME/.cargo/bin/cargo"

"$CARGO" build --offline --release
mkdir -p target/media-frames target/media-review docs
./target/release/agentop --demo --frames target/media-frames --size 140x45
./target/release/agentop --demo --once > target/demo-once.txt

python3 scripts/render_gif.py target/media-frames docs/hero.gif --scene startup,pace,flight
python3 scripts/render_gif.py target/media-frames docs/themes.gif --scene themes
python3 scripts/render_gif.py target/media-frames docs/pace.gif --scene pace
python3 scripts/render_gif.py --once target/demo-once.txt docs/once.png
