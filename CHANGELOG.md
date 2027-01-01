# Changelog

## 0.1.18

- `rsvsim spice` shows the results of the circuit's `.meas` lines, which ngspice itself leaves out when it writes a raw
  file, and the values of `.op`, `.tf`, `.pz`, `.sens` and `.noise` analyses.
- `rsvsim spice --compat hspice|ltspice|pspice` (and `rsvsim sweep`) runs circuits written for other simulators, and
  says which lines it changed or ngspice can't read. `examples/spice-compat` has a circuit of each.
- `rsvsim spice --save "v(out)"` saves only the signals you name, for smaller files.
- Raw files: those of ngspice 47 with `.options interp` open, all values of an operating point are there, and poles,
  sensitivities, impedances and noise have their names and units.
- `rsvsim debug --trace` no longer leaves an empty trace file now and then.
- Large waveforms are drawn much faster, and a new project builds faster after the first one.

## 0.1.17

- Waveforms take much less memory: a 48 MB raw file with two signals needs 184 MB in the window instead of 388 MB, and
  CSV, VCD and FST files gain as well. Opening them and zooming no longer needs more for a moment.

## 0.1.16

- `rsvsim vision`: the Spectrum and Eye panels calculate when **Run** is pressed, not by themselves, and **Reset**
  clears the result. A closed panel keeps nothing in memory.
- An icon in place of the words Pop out and Dock on the panels.
- `rsvsim vision` uses less memory: a signal of a raw or CSV file that is shown is no longer copied, and a signal that
  nothing uses any more is freed.

## 0.1.15

- `rsvsim vision`: measure on the waves. **Measure** in the toolbar (`M`) shows rise and fall time, slew rate, pulse
  width, period, frequency, duty cycle or the distance between two points at the mouse; click keeps it on the plot.
- Copy a measurement as an ngspice `.meas` line for the netlist.
- Horizontal cursors: right-click an analog panel, then drag the line.
- Table of values under the waves: each signal at A and B, slope, minimum, maximum, average and RMS.
- Calculator for DC and AC analyses, in `rsvsim calc`, `rsvsim plot`, the window and MCP: bandwidth, unity-gain
  frequency, phase and gain margin, switching point, gain, output swing, noise margins, and formulas such as
  `v(out)/v(in)`. In the window the results are marked on the curves.
- `rsvsim calc --analysis tran|dc|ac` picks the analysis of a raw file.
- Compare analog results: `rsvsim wave diff` reads raw and CSV files too, with `--tol 1%` or `10mV` and `--time-tol`,
  and compares runs with different time steps. The window has the same tolerance in the Analysis panel.
- `rsvsim wave export` writes signals as a CSV table or as ngspice PWL sources; so does File > Export in the window.
- Spectrum of a signal: `rsvsim wave spectrum`, the Spectrum panel in the window, `thd()`, `snr()`, `sndr()`, `sfdr()`
  and `enob()` in the calculator. Reads converter data at a clock's edges, and saves plots, tables and raw files.
- Eye diagram and jitter: `rsvsim wave eye`, the Eye panel in the window, and `jitter()`, `jitterpp()`, `pjitter()`,
  `ccjitter()`, `eyeh()` and `eyew()` in the calculator.
- `rsvsim sweep` runs an ngspice circuit for many values of a parameter, part, size, temperature or corner, and
  gives the measurements of every run as a table, CSV, plot or raw file.
- Your own functions in formulas: `rsvsim calc --define "vov(g, s) = v(g) - v(s) - 0.45"`, or My functions in the
  window's Calculator.
- Bus to analog and back: `dac()`, `adc()`, `logic()`, `bus()` and `sample()` in the calculator, and Convert in the
  window's right-click menu.
- One signal over another: `rsvsim plot --vs`, the X-Y panel, and Use as X axis for DC and AC analyses.
- Curves of a DC analysis with several outer sweeps are named by all of them.
- PNG plots have their text on Linux without Arial.
- Dense analog waves are drawn with an even line; rising edges looked thick.
- `rsvsim wave meas CIRCUIT RESULT` runs a netlist's `.meas` lines on a saved result.
- `rsvsim init --rc` also creates a `.rsvsimrc` for the project, with every setting commented out.

## 0.1.14

- `rsvsim debug` and `debug --gui` work with Docker (`--backend docker`, or `build.backend = docker`).
- `rsvsim doctor` shows where Verilator and ngspice run, on this computer or in the Docker image, and offers to save
  the choice in `.rsvsimrc`; nothing is written before you agree. `rsvsim doctor --choose` asks again.
- `doctor` no longer reports Verilator and the C++ compiler as missing when they run in Docker.
- Windows: `ngspice_con.exe` is used instead of `ngspice.exe`, so no message box or window opens.
- `rsvsim wave` is for checks in the terminal (`query`, `diff`) and `rsvsim vision` for the window. Plain `rsvsim wave`
  still opens the window: `rsvsim-vision`; GTKWave and Surfer are no longer looked for.
- Fixed: `rsvsim debug` stopped at the start with a testbench that writes a trace (`$dumpvars`).

## 0.1.13

- The debugger console of `rsvsim-vision`, and `rsvsim debug` in a terminal, start with the rSVsim logo and version.
- `history` in the debugger lists the commands typed. In `rsvsim-vision`, `history save FILE` writes the whole console
  to a file; `-commands` writes only the commands (in a terminal too) and `-force` replaces a file.
- A right click in the console has Copy All and Save Output.

## 0.1.12

- `rsvsim-vision`: a file opens with empty plots, whatever its type and size: pick the signals in the list, or name
  them with `--add`. Before, small files were plotted whole, which could make a big raw file slow to open. A saved
  session still opens with its signals, and `--export` without `--add` still picks some.
- `rsvsim-vision`: a click on a file in the left panel only lists its signals. The plots in front stay, and other
  files stay unfolded. Picking a signal goes to the tab of its file.

## 0.1.11

- `rsvsim mcp`: an MCP server for Claude Code and other clients. Its tool runs any rsvsim command (run, lint, spice,
  plot, calc, ...) in a folder and returns the output.
- `rsvsim-vision`: File ▸ MCP Server lets a client work in the open window: files and tabs, signals, zoom, cursors,
  values, the calculator, the debugger, and pictures of the window. Start and Stop, with a port of your choice;
  `--mcp-serve[=PORT]` starts it with the window (also `rsvsim vision` and `rsvsim debug --gui`). It listens on this
  computer only and needs a token. Clients connect with `rsvsim mcp --attach`.

## 0.1.10

- EPS export fits a normal page (A4 and Letter): wide plots were cut off in viewers that ignore the size in the
  file. A `.ps` file is now a document of its own that sets its page size.
- `rsvsim-vision`: the Export window has EPS and PS as separate formats, and a Page line for PDF and PS: as large
  as the plot, or A4 or Letter, portrait or landscape.
- `rsvsim-vision`: the preview in the Export window fits the window, so the Export button is always visible.

## 0.1.9

- `rsvsim-vision`: tabs. Each file has a tab of its own, and each analysis of an ngspice raw file, with
  its own windows, zoom and cursors. The left panel lists the files; "+ Add files", or dropping files on the
  window, adds to the list. DC and AC no longer need a second window; right-click a tab to open it in one.
- `rsvsim-vision`: right-click a file ▸ Reload reads it again after another simulation and keeps the layout.
- `rsvsim-vision`: DC and AC plots have the overview in the toolbar too.
- `rsvsim-vision`: windows are independent. Each has its own zoom, cursors A and B, Auto/Analog/Digital, log x, width
  of the name column and "Zoom back"; the toolbar, menus, overview and Export are for the framed window. Closing a
  window closes its signals with it.
- `rsvsim-vision`: a signal can be shown in several windows of a tab.
- `rsvsim-vision` takes several files; `--analysis 2` picks an analysis by its number.
- `rsvsim-vision`: a line at the top of each window of an ngspice raw file names the analysis and when it ran,
  for example `Transient analysis @2025-12-25 10:31:02`.

## 0.1.8

- `rsvsim-vision`: drag the line between the names and the plot to change the width of the name
  column (remembered; double-click fits the names). It starts only as wide as names and values need.
- `rsvsim-vision`: the time axis is below analog panels; windows with only logic keep it on top.
- `rsvsim-vision`: an overview in the toolbar shows the whole run; drag its frame or the frame's
  edges to choose the visible part.

## 0.1.7

- `rsvsim spice --backend docker` runs the ngspice in the Docker image `docker.image`; to always
  use it: `rsvsim config set spice.backend docker`. Your own ngspice stays the default.
- `rsvsim config set docker.pdk <folder>`: circuits can use the PDKs in that folder with Docker.

## 0.1.6

- Calculator: `rsvsim calc "rms(v(out))"` on the command line, and a Calculator panel in
  `rsvsim-vision` with measurements (average, RMS, frequency, duty cycle, rise and fall time, slew
  rate, overshoot, delay, ...), math functions, units and a list of results. Right-click a signal to
  measure it; Ctrl+click selects several. `rsvsim plot --expr` has the same functions.
- Derived signals moved from the Analysis panel to the Calculator.
- Formulas: plain decimal numbers are ordinary math now (`1/3` was 0 and `2*8` was 0); `**` is a
  power; `10k`, `5ns` and `pi` work.
- Fixed: a flat part of an analog derived signal could be drawn as a slope.

## 0.1.5

- `rsvsim-vision`: "Fit vertical" (Shift+F, toolbar, View and right-click menus) puts panels
  back to equal heights; "Fit" is now called "Fit horizontal" (F).
- The About window shows the logo.

## 0.1.4

- `rsvsim run --example` writes a small counter project to `./counter` and runs it, to try a new
  installation. The packages have the same files in `examples/counter`.
- `rsvsim setup --install` installs Verilator and a C++ compiler on Linux, macOS and Windows, or
  sets up Docker with `--docker`, and ends with a test simulation. On Ubuntu 22.04 to 26.04 and
  Debian 12 and 13 it builds Verilator 5.054, because theirs is too old.
- Verilator 5.036 is the oldest that works, not 5.025: `rsvsim setup` and `doctor` now say so
  instead of failing later with "Unknown --make system".
- Fedora: its Verilator package works (rSVsim didn't find its folder).

## 0.1.3

- One command installs rSVsim on Linux and macOS, and updates it (see README.md).

## 0.1.2

- `rsvsim-vision`: analog signals fill the window, with a value axis and grid. Merge signals
  into one panel (each unit has its own axis) or split them; drag the edge between panels to
  change their height; add windows (two columns of equal cells) and drag signals between them.
  `Auto | Analog | Digital` switches how signals are drawn; Auto picks by signal. DC/AC plots
  have the panels and windows too. Fit starts at the first saved sample.
- Windows: `rsvsim-vision` keeps its taskbar icon when it starts on a busy computer.

## 0.1.1

First release.

- `--backend docker` failed with "Can't write file" in a project without a `build` folder, and
  with "Permission denied" (ccache) on Linux; C++ errors in the container are now shown.
- Windows: simulations link again with GCC 16 (MSYS2's current version); `rsvsim debug` and
  Rust-test models link; g++ works when its folder is not on PATH; an edit that
  keeps a file's size is no longer missed.
- `rsvsim-vision` starts without a file: choose one with File ▸ Open. On Windows no console
  window opens with it.
- macOS: Apple clang is preferred over a Homebrew GCC that comes first in PATH.

- `rsvsim help`: the commands grouped by task, environment variables and exit status; every
  command's page has examples.
- `rsvsim setup`, `doctor`, `config`: find, check and save the C++ compiler and Verilator
  (`~/.rsvsimrc`); MinGW-w64 on Windows.
- `rsvsim init`, `lint`, `build`, `run`, `clean`: build and run SV testbenches without make or
  Perl; readable Verilator errors with hints; `--watch`; `--trace vcd|fst`; `--json`.
- `--backend docker`: the same commands in Verilator's official image.
- `rsvsim test-sv`: parallel testbench runs with timeouts, seeds, fail patterns, JUnit XML and
  `--rerun-failed`.
- `rsvsim cov`: coverage summary and annotated sources.
- `rsvsim wave`, `wave query`, `wave diff`: open, query and compare VCD/FST traces.
- `rsvsim plot`: digital, bus and analog lanes from VCD/FST/CSV and ngspice raw files
  (ASCII or binary, transient) as SVG, PNG or HTML.
- DC and AC analyses from ngspice raw files in `rsvsim plot`: Bode plots (dB/phase on a log
  axis), DC sweep families, `vdb()`/`vp()`-style names, `--analysis`; checked against
  ngspice's `.meas` results.
- `rsvsim spice`: run ngspice (from `tools.ngspice` in `.rsvsimrc`, else PATH) and plot or
  view the result; `rsvsim doctor` reports ngspice.
- `rsvsim vision` / `rsvsim-vision`: waveform window (egui) for VCD/FST/CSV/ngspice raw
  files: signal tree, zoom and pan, two cursors with Δt, edge jumps, hex/dec/bin/analog
  lanes, groups, sessions, `--screenshot`. Analysis panel: derived signals (`--expr`),
  search, glitches, compare with a second run (`--compare`), log markers (`--log`). DC and
  AC raw files open in a sweep view (Bode panels, DC families, cursors with readouts).
- `rsvsim plot --expr NAME=EXPR`: derived signals.
- `rsvsim debug`: step-through debugger (time slots, breakpoints, watches, peek/poke through
  VPI, `$stop` to the prompt, step back by replay). `--gui`: the same in the
  rsvsim-vision window, with live waves, buttons, breakpoints, a console and a source
  view with values. `!COMMAND` runs a shell command from the debugger prompt or console.
- rsvsim-vision: menu bar (File, View, Debug, Help) with native Open/Save dialogs (`rfd`), a
  keyboard-and-mouse Help window, panels that keep their size; Help/About as separate OS
  windows, and Pop out / Dock for the debug and Analysis panels (egui immediate viewports,
  after Rxcircuit's `window.rs`); on macOS the menus are in the system menu bar (`muda` 0.19,
  macOS only; Linux and Windows keep the in-window menu bar).
- rsvsim-vision themes and Settings: Light (default), Dark, Classic (black, as in GTKWave) and
  System; icon colour indigo (default), teal or light (window and Dock icon change at once). Saved
  in `.rsvsimrc` as `vision.theme` / `vision.icon`; `--theme` for one run. Settings… (⌘,) on
  macOS, File ▸ Preferences… (Ctrl+,) elsewhere. Logos in `assets/logo/`.
- Vector export: `rsvsim plot -o x.pdf|x.ps|x.eps` and rsvsim-vision File ▸ Export waves… /
  Export plot… (DC/AC) write PDF, SVG, PostScript/EPS or PNG; text stays text
  (`rsvsim-wave/src/vector.rs`, no new dependency). The Export window chooses format, range
  (view, everything, cursors A–B), whether cursors A and B are drawn (lines, labels and
  B−A in the header), width and title, with a preview.
- rsvsim-vision: drag across the waves (or the DC/AC plot) to zoom to that range, as in
  GTKWave; View ▸ Zoom back (`B`) returns to the previous view. Middle-drag or Alt+drag pans.
- Packaging with the indigo icon: macOS releases ship `rsvsim-vision.app` (icns with Apple's
  icon margin, ad-hoc signed; `scripts/macos_app.sh`), Windows `.exe`s carry `rsvsim.ico` /
  `rsvsim-vision.ico` (`build.rs`, `winresource`). Icons are generated from the logos
  (`cargo run -p rsvsim-vision --example icons`). Started without a file (Finder, Dock,
  Explorer), rsvsim-vision asks for one; `rsvsim vision` also finds the window inside
  `rsvsim-vision.app` next to it or in Applications.
- rsvsim-vision: right-click on the waves (or the DC/AC plot) opens a menu (cursor A/B here,
  zoom in/out here, fit, zoom back, the lane's own menu, log x, export). Cursor B moved from
  right-click to Shift+click.
- `rsvsim test` and the `rsvsim` library (forked from Marlin 0.21.1): HDL modules as Rust
  structs, on Windows too; `rsvsim::random` shrinking random tests; `rsvsim::debug` model
  debugger.
