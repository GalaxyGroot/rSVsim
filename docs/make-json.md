# Verilator `--make json`: what rSVsim's build driver reads

Recorded in P1b on 2026-12-23 from a real run of Verilator 5.054
(`verilator/verilator:v5.054`, linux/arm64, g++ 13.3). Script:
`scripts/p1b_docker_verilator.sh`; output in `target/p1b/` (`log.txt`, `Vcounter.json`,
`binary.json`). Emitter source: `../verilator.054/src/V3EmitMkJson.cpp`.

## How to get it

```sh
verilator --cc  --make json [--timing] --Mdir OBJ top.sv                 # model only (library / Marlin)
verilator --main --exe --timing --make json --Mdir OBJ tb.sv             # SV testbench (rsvsim run)
```

- `--binary` can't be used: it implies `--build`, and Verilator refuses `--make` together with
  `--build` (V3Options.cpp:977). `--main --exe` gives the same program (`--main` implies
  `--cc` and writes `V<top>__main.cpp`).
- The file is `<Mdir>/<prefix>.json` (prefix defaults to `V<top>`).

## Schema (version 1)

```jsonc
{
  "version": 1,
  "system":  { "perl": "perl", "python3": "python3",
               "verilator_root": "/usr/local/share/verilator", "verilator_solver": "" },
  "options": {
    "cflags":  ["-DVL_TIME_CONTEXT"],   // from -CFLAGS and from --main; OMITTED when empty
    "ldflags": [...],                   // from -LDFLAGS; OMITTED when empty
    "system_c": false, "coverage": false, "dpi": false,
    "use_timing": true,                 // the design uses timing, not just "--timing was given"
    "threads": 1,
    "trace": false, "trace_fst": false, "trace_saif": false, "trace_vcd": false
  },
  "sources": {                          // every list is OMITTED when empty
    "global":       [".../include/verilated.cpp", ".../verilated_timing.cpp", ".../verilated_threads.cpp"],
    "classes_slow": [...], "classes_fast": [...],   // classes_fast includes V<top>__main.cpp with --main
    "support_slow": [...], "support_fast": [...],
    "user_classes": [...],              // .cpp files given on the command line
    "deps":         [...]               // inputs, for rebuild checks (verilator_bin, std .sv, user .sv)
  },
  "submodules": [ { "prefix", "top", "directory", "sources", "cflags", "deps", "verilator_args" } ]
                                        // only with --hierarchical
}
```

Seen in the two runs:

| | `Vcounter.json` (`--cc --timing`, no delays) | `binary.json` (`--main --exe --timing`) |
|---|---|---|
| `options.cflags` | absent | `["-DVL_TIME_CONTEXT"]` |
| `use_timing` | false | true |
| `global` | verilated, verilated_threads | + verilated_timing |
| `classes_fast` | V, root__0 | + `__main` |

## What is NOT in the file (the driver must add it)

These come from `include/verilated.mk.in` and the generated `V<top>_classes.mk`:

- Include dirs: `-I<Mdir> -I<root>/include -I<root>/include/vltstd`.
- Defines: `-DVERILATOR=1 -DVM_COVERAGE=<coverage> -DVM_SC=<system_c> -DVM_TIMING=<use_timing>
  -DVM_TRACE=<trace> -DVM_TRACE_FST -DVM_TRACE_VCD -DVM_TRACE_SAIF -DVM_VPI=<0|1>`, all from
  `options` (VM_VPI isn't in the JSON: the driver knows if it passed `--vpi`).
- Language standard: `-std=c++20` when `use_timing` (gcc also wants `-fcoroutines`), else the
  configured default. MSVC: `/std:c++20 /await:strict` (P4).
- Link: threads (`-pthread`), `-llz4 -lz` when `trace_fst`, then `ldflags`.

## Checked

Step 8 of the script compiled `binary.json`'s sources with one `g++` command (flags above,
no make, no Perl) and the program printed `PASS`. That step left out `options.cflags`
(`-DVL_TIME_CONTEXT`) and still worked; the driver passes it anyway.

## Implemented

`crates/rsvsim-toolchain/src/makejson.rs` (reader) and `driver.rs` (build driver, P1c). One
difference from `verilated.mk`: GCC on macOS gets `-O2` instead of `-Os` (Homebrew GCC 16.1
link bug, see the plan's P1c notes).

## Notes for the driver (P1c) and Docker (P4a)

- Treat every missing list as empty. Check `version == 1`; reject others with a clear error.
- Paths are absolute and use `/` (`filenameSlashPath`), also on Windows.
- Under the Docker backend the paths are container paths (`/work/...`,
  `/usr/local/share/verilator/...`). The `global` sources and headers exist only in the
  image, so the C++ compile must also run in the container (map `/work` back with
  `DockerRun::to_host_text` only for messages).
- Fallback if the schema changes: parse `V<top>_classes.mk` (`VM_CLASSES_FAST`, etc.).
