#!/usr/bin/env bash
# rSVsim P4a: check the docker backend against the native one.
# Run from anywhere (Docker Desktop must be running):
#   bash scripts/p4a_docker_check.sh
# Pulls verilator/verilator:v5.054 on first use. Uses a temporary .rsvsimrc
# path (never your real one). Everything goes to rSVsim/target/p4a/log.txt.
set -u
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/target/p4a"
rm -rf "$OUT"; mkdir -p "$OUT"
LOG="$OUT/log.txt"
# Homebrew rustup on macOS, if that is where cargo is
[ -d /opt/homebrew/opt/rustup/bin ] && export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
export RSVSIM_RC="$OUT/none.rsvsimrc"   # not created
export NO_COLOR=1
PASS=(); FAIL=()
step() { echo; echo "===== $*" | tee -a "$LOG"; }
run() {
  echo "\$ $*" | tee -a "$LOG"
  "$@" 2>&1 | tee -a "$LOG"
  local s=${PIPESTATUS[0]}
  echo "[exit $s]" | tee -a "$LOG"
  return $s
}
check() { if "$@"; then PASS+=("$NAME"); echo "PASS: $NAME" | tee -a "$LOG"; else FAIL+=("$NAME"); echo "FAIL: $NAME" | tee -a "$LOG"; fi; }

step "1. Docker is running"
run docker version --format 'client {{.Client.Version}} / server {{.Server.Version}} {{.Server.Os}}/{{.Server.Arch}}' \
  || { echo "Docker is not running: start Docker Desktop and run this again." | tee -a "$LOG"; exit 1; }

step "2. Build rsvsim"
run cargo build -q --manifest-path "$ROOT/Cargo.toml" -p rsvsim-cli || exit 1
RSV="$ROOT/target/debug/rsvsim"

# a copy of the example, so its build folder stays clean
P="$OUT/counter"
cp -R "$ROOT/examples/counter" "$P"
rm -rf "$P/build" "$P/counter.vcd"
cd "$P"

step "3. doctor"
run "$RSV" doctor

step "4. native run"
run "$RSV" run --backend native > "$OUT/native.out" 2>&1
NATIVE=$?
rm -f counter.vcd

step "5. docker run (pulls the image the first time)"
run "$RSV" run --backend docker > "$OUT/docker.out" 2>&1
DOCKER=$?
NAME="docker run passes"; check test $DOCKER -eq 0
NAME="same exit code as native"; check test $DOCKER -eq $NATIVE
# the simulation's own lines (PASS, q=...), without paths and rsvsim's progress
sim_lines() { grep -E '^(q=|PASS|FAIL)' "$1"; }
NAME="same simulation output"; check diff <(sim_lines "$OUT/native.out") <(sim_lines "$OUT/docker.out")
NAME="trace written on the host"; check test -s counter.vcd
NAME="program in build/<name>/docker"; check test -x build/tb_counter/docker/Vtb_counter

step "6. docker rebuild after no change"
run "$RSV" run --backend docker > "$OUT/docker2.out" 2>&1
S=$?; NAME="second docker run passes"; check test $S -eq 0

step "7. docker lint"
run "$RSV" lint --backend docker
S=$?; NAME="docker lint runs (0 clean, 1 warnings)"; check test $S -le 1

step "8. docker syntax error: host path and caret"
mkdir -p "$OUT/bad" && cd "$OUT/bad"
printf 'module bad;\n  initial begin\n    $display("x")\n  end\nendmodule\n' > bad.sv
run "$RSV" run --backend docker bad.sv > "$OUT/bad.out" 2>&1
NAME="error points at bad.sv on the host"; check grep -q -- '--> bad.sv:' "$OUT/bad.out"
NAME="no /work paths left"; check bash -c "! grep -q '/work/' '$OUT/bad.out'"

step "9. docker --json"
cd "$P"
"$RSV" --json run --backend docker > "$OUT/json.out" 2>"$OUT/json.err"
cat "$OUT/json.out" "$OUT/json.err" >> "$LOG"
NAME="json says ok"; check grep -Eq '"ok": ?true' "$OUT/json.out"

step "9b. docker coverage (P5)"
run "$RSV" cov --backend docker > "$OUT/cov.out" 2>&1
S=$?; NAME="docker cov runs"; check test $S -eq 0
NAME="coverage summary printed"; check grep -q '^coverage: ' "$OUT/cov.out"
NAME="host paths in the summary"; check grep -q 'rtl/counter.sv' "$OUT/cov.out"
NAME="annotated sources written"; check test -f build/tb_counter/cov/annotated/counter.sv

step "10. clean"
run "$RSV" clean
NAME="clean removes build"; check test ! -e build

step "Summary"
echo "passed: ${#PASS[@]}  failed: ${#FAIL[@]}" | tee -a "$LOG"
for f in ${FAIL[@]+"${FAIL[@]}"}; do echo "  FAIL: $f" | tee -a "$LOG"; done
echo "log: $LOG"
[ ${#FAIL[@]} -eq 0 ]
