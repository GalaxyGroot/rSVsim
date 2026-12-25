#!/usr/bin/env bash
# Check `rsvsim plot` and `rsvsim spice` on real ngspice output (P8e: transient,
# DC and AC).
# Needs ngspice (`brew install ngspice`, `sudo apt install ngspice`), or
# NGSPICE=/path/to/ngspice for one that isn't on PATH.
# Run from the rSVsim folder: bash scripts/ngspice_raw_check.sh
# Everything is logged to target/ngspice/log.txt.
set -u
cd "$(dirname "$0")/.."
out=target/ngspice
mkdir -p "$out"
log="$PWD/$out/log.txt"
: > "$log"
pass=0; fail=0
say() { echo "$*" | tee -a "$log"; }
check() { if "$@" >> "$log" 2>&1; then say "PASS: $name"; pass=$((pass+1)); else say "FAIL: $name"; fail=$((fail+1)); fi; }

ngspice="${NGSPICE:-ngspice}"
say "===== tools"
"$ngspice" --version 2>&1 | head -2 | tee -a "$log"
cargo build -q -p rsvsim-cli >> "$log" 2>&1 || { say "cargo build failed"; exit 1; }
rsvsim="$PWD/target/debug/rsvsim"
export RSVSIM_RC="$PWD/$out/test.rsvsimrc"

cat > "$out/rc.cir" <<'NET'
* RC step response, tau = 1 us
V1 in 0 PULSE(0 1 0 1n 1n 10u 20u)
R1 in out 1k
C1 out 0 1n
.tran 10n 5u
.end
NET

say "===== ngspice runs"
name="ngspice writes a binary raw file"
check "$ngspice" -b -r "$out/rc_bin.raw" "$out/rc.cir"
name="ngspice writes an ASCII raw file"
check env SPICE_ASCIIRAWFILE=1 "$ngspice" -b -r "$out/rc_ascii.raw" "$out/rc.cir"
head -12 "$out/rc_ascii.raw" >> "$log" 2>&1

say "===== rsvsim plot"
cd "$out"
name="plot binary raw (SVG)"
check "$rsvsim" plot --file rc_bin.raw "v(out)" "v(in)" --title "rc binary" -o rc_bin.svg
name="plot ASCII raw (SVG)"
check "$rsvsim" plot --file rc_ascii.raw "v(out)" "v(in)" --title "rc ascii" -o rc_ascii.svg
name="ASCII and binary give the same curves"
check bash -c 'diff <(grep -o "class=\"analog\" d=\"[^\"]*\"" rc_bin.svg) <(grep -o "class=\"analog\" d=\"[^\"]*\"" rc_ascii.svg)'
name="plot PNG"
check "$rsvsim" plot --file rc_bin.raw "v(out)" "i(v1)" -o rc.png
name="plot HTML"
check "$rsvsim" plot --file rc_bin.raw "v(out)" -o rc.html
name="time axis reaches 5 us"
check bash -c '"$0" --json plot --file rc_bin.raw "v(out)" -o j.svg | grep -q "\"to\": \"5 us\""' "$rsvsim"
cd - > /dev/null

say "===== DC and AC (P8e) against ngspice's own .meas values"
name="AC band-pass and DC NMOS family match .meas"
check env RSVSIM_TEST_NGSPICE="$(command -v "$ngspice" || echo "$ngspice")" cargo test -q -p rsvsim-wave --test ngspice

say "===== rsvsim spice (ngspice from tools.ngspice in .rsvsimrc)"
"$rsvsim" config set tools.ngspice "$(command -v "$ngspice" || echo "$ngspice")" >> "$log" 2>&1
cat > "$out/bp.cir" <<'NET'
* rc band pass
vin in 0 dc 0 ac 1
R1 in mid 1k
C1 mid 0 1n
C2 mid out 500p
R2 out 0 1k
.ac dec 10 1k 10meg
.end
NET
name="rsvsim spice runs an AC circuit and plots a Bode diagram"
check "$rsvsim" spice "$out/bp.cir" --plot "v(out)" --plot "vp(out)" -o "$out/bode.png"

say "===== Summary"
say "passed: $pass  failed: $fail"
say "log: $log   plots: $PWD/$out/rc.png, rc_bin.svg, rc.html, bode.png"
