#!/usr/bin/env bash
# rSVsim P1b: check Verilator in Docker and record what rSVsim needs.
# Run from anywhere:  bash scripts/p1b_docker_verilator.sh
# Shows every command and its output, and saves everything to
# rSVsim/target/p1b/log.txt (plus the --make json files).
# Optional argument: another image, e.g. verilator/verilator:latest
set -u
# Tags to try, in order (Docker Hub has no 5.054 tag); or pass one as $1.
if [ $# -ge 1 ]; then TAGS=("$1"); else
  TAGS=(verilator/verilator:v5.054 verilator/verilator:stable verilator/verilator:latest)
fi
PLATFORM=()   # set to (--platform linux/amd64) if the image has no arm64 build
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/target/p1b"
rm -rf "$OUT"; mkdir -p "$OUT"
LOG="$OUT/log.txt"
step() { echo; echo "===== $*" | tee -a "$LOG"; }
# show each command and its output on screen and save both to the log
run()  {
  echo "\$ $*" | tee -a "$LOG"
  "$@" 2>&1 | tee -a "$LOG"
  local s=${PIPESTATUS[0]}
  echo "[exit $s]" | tee -a "$LOG"
  return $s
}
# docker run with the rSVsim folder mounted at /work
drun() { run docker run --rm ${PLATFORM[@]+"${PLATFORM[@]}"} -v "$ROOT":/work -w /work "$@"; }

step "1. Docker is running"
run docker version --format 'client {{.Client.Version}} / server {{.Server.Version}} {{.Server.Os}}/{{.Server.Arch}}' \
  || { echo "Docker is not running: start Docker Desktop and run this again." | tee -a "$LOG"; exit 1; }

step "2. Pull the Verilator image (tries: ${TAGS[*]})"
IMAGE=""
for t in "${TAGS[@]}"; do
  if run docker pull "$t"; then IMAGE="$t"; break; fi
  # no arm64 build? use the amd64 one (Docker Desktop emulates it; slower)
  if tail -3 "$LOG" | grep -qi 'no matching manifest'; then
    if run docker pull --platform linux/amd64 "$t"; then
      IMAGE="$t"; PLATFORM=(--platform linux/amd64); break
    fi
  fi
done
if [ -z "$IMAGE" ]; then
  echo "No Verilator image could be pulled. List the tags with:" | tee -a "$LOG"
  echo "  open https://hub.docker.com/r/verilator/verilator/tags" | tee -a "$LOG"
  echo "then run: bash $0 verilator/verilator:<tag>" | tee -a "$LOG"
  exit 1
fi
echo "Using image: $IMAGE ${PLATFORM[*]:-}" | tee -a "$LOG"
run docker image inspect --format 'image arch: {{.Os}}/{{.Architecture}}  created: {{.Created}}' "$IMAGE"

step "3. Verilator version, root, compiler inside the image"
drun "$IMAGE" --version
drun "$IMAGE" --getenv VERILATOR_ROOT
drun --entrypoint g++ "$IMAGE" --version

step "4. Lint the test inputs"
drun "$IMAGE" --lint-only -Wall tests/sv/counter.sv
drun "$IMAGE" --lint-only -Wall --timing tests/sv/hello_timing.sv

step "5. Build and run an SV testbench with #delays (--binary --timing)"
drun --entrypoint bash "$IMAGE" -c \
  'verilator --binary --timing -j 0 --Mdir target/p1b/obj_hello tests/sv/hello_timing.sv && ./target/p1b/obj_hello/Vhello_timing'

step "6. --make json (the file rSVsim's build driver will read)"
drun --entrypoint bash "$IMAGE" -c \
  'verilator --cc --make json --timing --Mdir target/p1b/obj_json tests/sv/counter.sv && ls target/p1b/obj_json'
cp "$OUT"/obj_json/*.json "$OUT"/ 2>/dev/null && echo "copied: $(ls "$OUT"/*.json)" | tee -a "$LOG"

step "7. --make json for a testbench (--main --exe; --binary implies --build, which --make refuses)"
drun --entrypoint bash "$IMAGE" -c \
  'verilator --main --exe --timing --make json --Mdir target/p1b/obj_json_bin tests/sv/hello_timing.sv && ls target/p1b/obj_json_bin'
cp "$OUT"/obj_json_bin/Vhello_timing.json "$OUT"/binary.json 2>/dev/null && echo "copied: $OUT/binary.json" | tee -a "$LOG"

step "8. Build that testbench from the JSON with g++ only (no make): what rsvsim's build driver will do"
drun --entrypoint bash "$IMAGE" -c '
set -e
J=target/p1b/obj_json_bin/Vhello_timing.json
R=$(verilator --getenv VERILATOR_ROOT)
SRCS=$(python3 -I -c "import json,sys; s=json.load(open(sys.argv[1]))[\"sources\"]; print(\" \".join(f for k in (\"global\",\"classes_slow\",\"classes_fast\",\"support_slow\",\"support_fast\",\"user_classes\") for f in s.get(k,[])))" "$J")
set -x
g++ -std=c++20 -fcoroutines -O1 -Itarget/p1b/obj_json_bin -I$R/include -I$R/include/vltstd \
  -DVERILATOR=1 -DVM_COVERAGE=0 -DVM_SC=0 -DVM_TIMING=1 -DVM_TRACE=0 -DVM_TRACE_FST=0 \
  -DVM_TRACE_VCD=0 -DVM_TRACE_SAIF=0 -DVM_VPI=0 \
  $SRCS -pthread -o target/p1b/hello_direct
./target/p1b/hello_direct'

step "Done"
echo "Log: $LOG" | tee -a "$LOG"
grep -E '^\[exit [1-9]' "$LOG" >/dev/null && echo "Some steps failed; see the log." | tee -a "$LOG" || echo "All steps passed." | tee -a "$LOG"
