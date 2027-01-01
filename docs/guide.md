# rSVsim guide

The short introduction is in the [README](../README.md).

Run Verilog/SystemVerilog simulations with [Verilator](https://verilator.org) on Windows,
Linux and macOS through one command-line tool, `rsvsim`, and test HDL modules from Rust.

No make or Perl is needed: rsvsim runs `verilator_bin` and your C++ compiler itself. With
`--backend docker`, only Docker is needed.

**Status: 0.1.5, tested on macOS.** Linux and Windows (MinGW-w64) run the same tests in CI
(`.github/workflows/ci.yml`).

## Install

On macOS and Linux the README's one-line command installs `rsvsim` and `rsvsim-vision`. By hand:
download the archive for your system from the GitHub release, unpack it and put `rsvsim` and
`rsvsim-vision` (the waveform window) together on your PATH. On macOS the window comes as
`rsvsim-vision.app`: keep it next to `rsvsim` or drag it to Applications (`rsvsim vision`
finds it in both places). The app is signed ad hoc, not by an Apple developer ID, so the first
time right-click it and choose Open (or run `xattr -dr com.apple.quarantine
rsvsim-vision.app`). Started from Finder, the Dock or Windows Explorer, the window is empty:
choose a file with File ▸ Open. Or build them:
`cargo install --path crates/rsvsim-cli` and `cargo install --path crates/rsvsim-vision`.
On Linux, building `rsvsim-vision` needs `libxkbcommon-dev libwayland-dev libx11-dev
libxcursor-dev libxrandr-dev libxi-dev libgl1-mesa-dev` (Debian/Ubuntu names).

Then `rsvsim setup --install` installs Verilator and a C++20 compiler (it shows the commands and
asks first; `--docker` sets up Docker instead). Or install them yourself, Verilator 5.036 or
newer, and let rsvsim find them:

| OS | Verilator | C++ compiler |
|---|---|---|
| macOS | `brew install verilator` | Apple clang (`xcode-select --install`) |
| Linux | your distribution's package if 5.036+, else build it or use Docker | `g++` 10+ or `clang++` |
| Windows | MSYS2 UCRT64: `pacman -S mingw-w64-ucrt-x86_64-verilator mingw-w64-ucrt-x86_64-lz4` | MSYS2 UCRT64 `g++` (MSVC is not supported) |

```sh
rsvsim setup      # finds and checks the compiler and Verilator, saves them in ~/.rsvsimrc
rsvsim doctor     # shows what is found or missing, with the fix for your OS
rsvsim doctor --choose    # choose where Verilator and ngspice run: this computer or Docker
```

No Verilator at all? Install Docker and add `--backend docker` (or
`rsvsim config set build.backend docker`): everything then runs in Verilator's official image,
the debugger too. `rsvsim doctor` offers to save such a choice in `.rsvsimrc` and asks before it
writes.

## Use

```sh
rsvsim run --example               # try it: writes a counter project to ./counter and runs it
cd counter                         # (the same files are in examples/counter)
rsvsim run                         # build and run the testbench (prints PASS, writes counter.vcd)
rsvsim run --watch                 # rerun on every save
rsvsim lint                        # Verilator's lint, with readable errors
rsvsim test-sv --junit report.xml  # all testbenches in parallel, JUnit for CI
rsvsim cov                         # coverage summary + annotated sources
rsvsim wave query q --at 112ns     # a value from the trace
rsvsim wave query --first "q==5"   # when a condition first holds
rsvsim wave diff before.vcd after.fst   # where two runs first differ
rsvsim plot clk q q:analog -o q.png     # plot signals (SVG, PDF, PS/EPS, PNG or HTML with a hover cursor)
rsvsim plot --file rc.raw "v(out)" "i(v1)" -o rc.svg   # ngspice raw (ASCII or binary)
rsvsim calc rc.raw "rms(v(out))"   # calculate and measure (below)
rsvsim spice bp.cir --plot "v(out)" --plot "vp(out)" -o bode.png   # run ngspice, Bode plot
rsvsim vision                      # waveform window for the latest trace (below)
rsvsim debug                       # step-through debugger (below)
rsvsim init                        # write rsvsim.toml for the .sv files here
rsvsim run some_tb.sv              # or name the files (rsvsim.toml is then not used)
```

`rsvsim help` lists the commands by task; `rsvsim help <command>` shows a command's options
and examples.

`rsvsim.toml` holds the project (top module, sources, defines, trace, test cases);
`~/.rsvsimrc` holds your tools and defaults. `rsvsim init --rc` also creates a `.rsvsimrc` in the project
folder, for a project that needs other tools: it wins over the one in your home folder, and every line
in it is off until you remove its `#`. Most commands take `--json` (not `debug`).

### Debugger

`rsvsim debug` builds the testbench with VPI and steps it one time slot at a time:

```text
(rsvsim) b dut.count>=8 && err     break when a condition holds
(rsvsim) w dut.state               stop when a signal changes
(rsvsim) c                         continue (also stops at $stop and $finish)
(rsvsim) p dut.count               print a signal (any end of its name)
(rsvsim) set dut.count 0x40        set a signal (poke the driver, not a copy)
(rsvsim) s 5                       step 5 time slots; `until 1200ns`
(rsvsim) back 2                    step back (replays the run to that point)
```

`-x file` runs commands from a file first. `!COMMAND` runs a shell command (`!ls`).

`rsvsim debug --gui` does the same in the `rsvsim-vision` window: Step, Step N, Continue,
Run until and Back buttons (F10, F5, Shift+F10), the waves of every signal growing as the
simulation runs (a green line marks the current time), a Breakpoints tab, a terminal-like
console (`% ` prompt, Enter runs any command above; `!ls` or any other line starting with `!`
runs in your shell, Stop or Ctrl+C ends it), and a Source tab that jumps to a `$stop`
line and shows each signal's value at cursor A next to its name. Right-click a lane name to
watch it or break on its current value. The Analysis panel works on the live data too.

For Rust tests, `rsvsim::debug::ModelDebugger`
gives a dynamic model the same commands at clock-cycle level.

### Plots

`rsvsim plot SIGNAL... -o out.svg|pdf|eps|png|html` draws digital lanes, buses with their values, and
analog curves from a VCD/FST trace, a CSV file or an ngspice raw file (`--file`; ASCII or
binary, transient analysis; branch currents appear as `i(v1)`). A signal can be any end of its name,
`scope.*` for a whole scope, plus a style: `:hex`, `:dec`, `:bin`, `:analog`, `:digital`.
`--from`/`--to` pick a time window, `--open` shows the result. PDF and PostScript (`.ps`/`.eps`,
also EPS for LaTeX) are vector drawings with real text in the standard fonts. The HTML page has a cursor that
shows every value under the mouse. `--expr NAME=EXPR` adds a derived lane (`diff=a-b`,
`hi=q[7:4]`, `sel?x:y`; Verilog-like widths). CSV files have a time column (unit from its name, e.g.
`time_ns`, or `--time-unit`) and one numeric column per signal, for example from `$fwrite` or
ngspice.

### Data and comparison

```sh
rsvsim wave diff old.raw new.raw --tol 10mV --time-tol 50ps   # analog values may be off a little
rsvsim wave export --file rc.raw "v(out)" -o out.csv          # the numbers as a table
rsvsim wave export --file tb.vcd clk q --high 1.8 -o in.pwl   # ngspice sources, to use with .include
rsvsim wave meas rc.cir rc.raw                                # run the netlist's .meas lines again
```

- `wave diff` reads VCD, FST, CSV and transient raw files. Digital signals must be the same. Analog
  ones are read between their samples, as two runs seldom have the same time steps. `--tol` is a part of
  the signal's largest value (`1%`), a value (`10mV`, only for voltages) or both (`10mV,1uA`); 0.1 % for signals it doesn't cover.
  The exit code is 1 when something differs, for scripts.
- `wave export` writes the table or, for `.pwl`, a voltage source for each signal (current sources for
  currents, one source for each bit of a bus). DC and AC analyses can be written as `.csv`. In a table
  every signal is a column of numbers, so a digital signal read back from it has ramps, not steps.
- `wave meas` needs no new simulation, so you can change a `.meas` line and see its result at once.

In the window, the tolerance is in the Analysis panel under the compared file, with the largest
difference of each analog signal, and File > Export also writes CSV and PWL.

### Spectrum

```sh
rsvsim wave spectrum --file amp.raw "v(out)" --freq 1k --from 1ms    # THD, SNR, SNDR, SFDR, ENOB, harmonics
rsvsim wave spectrum --file amp.raw "v(out)" -o spectrum.svg --log   # and a plot (.csv, .raw: the numbers)
rsvsim wave spectrum --file adc.vcd code --clock clk                 # a converter: a sample at each clock edge
rsvsim calc amp.raw "thd(v(out), 1k)" "enob(v(out))"
```

- The samples of an analog simulation are unevenly spaced; they are read at even steps first. The noise
  floor is then mostly the simulator's own: a small `.tran` step and tight `reltol` lower it.
- `--freq` is the frequency of the tone. With it only whole periods are used, so a few are enough.
  Without it the largest line is the tone.
- Leave out the start of the run, before the circuit has settled (`--from`).
- `--window`: `harris` (Blackman-Harris) unless there are only a few whole periods, then none (`rect`).
  THD, SNR and the others add up all of a line, so they hardly depend on it. The leakage of `hann` and
  `hamming` can hide small harmonics.
- THD counts harmonics 2 to 9 (`--harmonics`); higher ones count as noise. `--band 20,20k` leaves out
  everything outside, for an oversampling converter.
- ENOB is (SNDR - 1.76 dB) / 6.02 dB, for the signal as it is: use an input that fills the range.
- A two's complement output: `--expr "s=signed(code)" s`.

In the window: right-click a signal > Spectrum, or View > Spectrum panel, then press **Run**. After a
change of the settings press it again. **Reset** clears the result and frees its memory, and so does
closing the panel. Drag in the plot to zoom, double-click to zoom out.

### Eye diagram and jitter

```sh
rsvsim wave eye --file rx.raw "v(out)" -o eye.svg              # height, width, Q, jitter and a picture
rsvsim wave eye --file rx.raw --expr "d=v(p)-v(n)" d --rate 10G
rsvsim wave eye --file pll.raw "v(clk)" -o edges.csv           # a clock: period and cycle-to-cycle jitter
rsvsim calc pll.raw "pjitter(v(clk))" "ccjitter(v(clk))"
```

- All bits are drawn over each other. The eye height is the lowest one to the highest zero in the middle
  of the bit; the width is a bit without the peak-to-peak jitter; Q is (one - zero) / (sum of their RMS
  noise).
- Jitter is how far the edges are from even bit times. Those are a fit through all edges (no clock
  recovery loop). Give `--rate` (`10G`, or a bit's time: `100ps`) when single bits are rare, or `--clock`
  to use the rising edges of a clock; its own jitter then counts too.
- `Rise - fall` is how much later rising edges are than falling ones.
- A simulation has only the jitter that is in the circuit and its sources, and errors of its step size.

In the window: right-click a signal > Eye diagram and jitter, or View > Eye diagram panel, then press
**Run**. **Reset** clears the result and frees its memory.

### Parameter sweeps

`rsvsim sweep` runs an ngspice circuit once for every value and measures each run. The circuit's file is
not changed.

```sh
rsvsim sweep rc.cir -p r1=1k,2k,5k -m "tr=rise(v(out))"                    # a table
rsvsim sweep amp.cir -p cl=1p:100p:dec5 -p temp=-40,27,125 -m "bw(v(out))" -o bw.svg
rsvsim sweep inv.cir -p corner=tt,ss,ff -p vdd=1.6:2:0.1 -o inv.csv
rsvsim sweep amp.cir -p m1.w=1u:10u:lin10 --analysis ac -m "pm(v(out))" -o pm.raw --vision
```

- `-p NAME=VALUES`: a `.param`, a part (`r1`, `vdd`), a size (`m1.w`), `temp`, or `corner` for the section
  of the `.lib` line (`lib:mos_tt=mos_tt,mos_ss` if there are several). Values are a list or
  `FROM:TO:STEP`; the step can be `lin10` (points) or `dec5` (points a decade).
- With several `-p` every combination runs. In a plot or `.raw` file the first one is the x axis, and
  each value of the others gives a curve.
- Measured are the circuit's `.meas` lines and the `-m` formulas of the calculator.
- `--keep FOLDER` keeps each run's raw file. Runs go in parallel (`--jobs`), also with
  `--backend docker`.

### Calculator

The same formulas work in three places: `rsvsim calc` prints a result, `rsvsim plot --expr` draws
it, and the Calculator panel of `rsvsim vision` does both.

```sh
rsvsim calc "20*log10(2)"                          # plain math, no file needed
rsvsim calc rc.raw "rms(v(out))" "rise(v(out))"    # measure signals
rsvsim calc counter.vcd "freq(clk)" --from 20ns    # only a part of the run
rsvsim calc rc.raw                                 # a prompt with variables and `ans`
rsvsim calc --functions                            # every function
```

- Measurements: `avg rms stddev ymin ymax pp freq period duty rise fall slew overshoot delay cross
  value integ`. They weigh by time, so the uneven steps of ngspice don't matter. Edges are measured
  from 10 % to 90 %, delays at 50 %.
- Signals from signals: `deriv(x)`, `iinteg(x)` (running integral), `clip(x, 1us, 3us)`.
- Math: `sqrt ln log10 db sin atan2 fact ncr` and more, `pi`, `**` for powers (`^` is XOR of bits).
  Numbers take SPICE scales: `10k`, `2meg`, `5n`, `5ns`.
- Bus to analog and back: `dac(q, 0, 1.8)` (all zeros is 0 V, all ones 1.8 V), `adc(v(in), 8, 0, 1.8)`,
  `logic(v(q), 0.9)` (0 and 1), `bus(v(d2), v(d1), v(d0))` and `sample(v(in), clk)` (the value at each
  rising edge, held). A signed bus: `signed(q) * 0.01`.
- They mix: `v(out) - avg(v(out))` is a signal, `db(pp(v(out)) / pp(v(in)))` a number. Units follow
  (`v(a) * i(r)` is in W).

In the window, right-click a signal for **Measure** or **Send to Calculator**. Ctrl+click (⌘ on macOS)
selects several signals; with two, the right-click menu has their difference, sum, product, ratio and
delay. Measurements read the whole wave or the part between cursors A and B. **Plot** draws a formula
as a new lane, which can be used in other formulas and is saved with the session.

Your own functions work in all of them, for time signals and for DC and AC:

```sh
rsvsim calc --define "vov(g, s) = v(g) - v(s) - 0.45"      # kept in ~/.rsvsim_functions
rsvsim calc amp.raw "ymin(vov(in, tail))"
rsvsim calc --undefine vov
```

In the window they are under **My functions** in the Calculator. `RSVSIM_FUNCTIONS` names another file.

One signal over another instead of over time (or over the swept value):

```sh
rsvsim plot --file osc.raw "v(q)" --vs "v(i)" -o xy.svg
rsvsim plot --file mos.raw "i(vd)" --vs "v(gs)" -o id.svg
```

In the window: select two signals, right-click > Two signals > X-Y plot, or View > X-Y plot panel. In
DC and AC views right-click a signal > Use as X axis. **Convert** in the right-click menu turns buses
into analog signals and back.

DC and AC analyses have functions of their own, in the same three places (`rsvsim plot` takes the
formula in place of a vector):

```sh
rsvsim calc amp.raw --analysis ac "bw(v(out))" "pm(v(out)/v(in))" "gm(v(out)/v(in))"
rsvsim calc inverter.raw "trip(v(out))" "nml(v(out))" "nmh(v(out))"
rsvsim plot --file amp.raw --analysis ac "v(out)/v(in)" "gdelay(v(out))"
```

- AC: `bw` (3 dB bandwidth), `ugf` (unity-gain frequency), `gbw`, `dcgain`, `pm` and `gm` (phase and
  gain margin; give them the gain around the whole loop). An inverting gain, whose phase starts at
  180°, is counted from there.
- DC: `trip` (switching point, output = input), `maxslope` (gain), `swing` (output range where the
  gain is at least half its largest), `vil vih vol voh nml nmh` (noise margins).
- Both: `value(x, at)`, `cross(x, level)`, `slope`, `ymax`, `ymin`, `pp`, `xmax`, `xmin`, and curves
  such as `db`, `phase`, `gdelay` and `deriv`.
- With a nested sweep there is a result for each curve. Without `--analysis`, a file's transient
  analysis is used if it has one.

In the window, right-click a plot for **Measure**, or open the **Calculator** in the toolbar. Each
result stays in its list, is marked on the curves, and is saved with the session.

### ngspice: DC and AC analyses

`rsvsim plot` also draws DC and AC analyses from raw files, over the swept quantity:

- AC: `v(out)` is the magnitude in dB on a log frequency axis; `vp(out)` or `v(out):phase` the
  phase in degrees; also `vm()`, `vr()`, `vi()`, `db()`, `ph()` or `:mag`, `:re`, `:im`.
  One panel per signal, so `v(out) vp(out)` is a Bode plot.
- DC: a nested sweep (`.dc vds 0 3.5 0.05 vgs 0.5 3.5 0.5`) becomes one curve per outer value,
  labelled `v(g)=1 V`, ... .
- `--analysis ac|dc|tran|noise` picks one when the file has several; `--from 10k --to 1MEG`
  limits the axis. The HTML page reads every curve under the mouse.

`rsvsim spice circuit.cir` runs ngspice in batch mode and writes `circuit.raw` and
`circuit.log` (`--ascii` for a text raw file); `--plot SIGNAL... -o out.png` plots it and
`--vision` opens it. ngspice comes from `tools.ngspice` in `~/.rsvsimrc`
(`rsvsim config set tools.ngspice /path/to/ngspice`), else from PATH; `rsvsim doctor` shows
which one is used. The ngspice in a Docker image works too: name an image that has one, such as
`ghcr.io/galaxygroot/asic-tools`, and choose
it for every run, or for one with `--backend docker`:

```sh
rsvsim config set docker.image ghcr.io/galaxygroot/asic-tools
rsvsim config set spice.backend docker     # back to your own: native
```

If the circuit uses a PDK, name the folder with your PDKs too. SKY130 and IHP's are in the image
`ghcr.io/galaxygroot/open-pdks`, which copies them to a folder:

```sh
docker run --rm -v D:/pdks:/out ghcr.io/galaxygroot/open-pdks
rsvsim config set docker.pdk D:/pdks
```

The circuit can then use its full path, such as
`.lib "D:/pdks/sky130A/libs.tech/ngspice/sky130.lib.spice" tt`. On Windows only the circuit file
itself can: files that it includes must use relative paths. `PDK_ROOT` is set in the container.

Of your own files, the container sees the current folder if the circuit and the raw file are in it, else the
circuit's folder, so `.include` and `.lib` files must be there too. `docker.image` is also the
image `--backend docker` simulates Verilog in, so it needs Verilator if you use both.

Note that ngspice's own `.meas` reads an AC `v(out)` as its real part.

ngspice leaves the `.meas` lines out when it writes a raw file, so rSVsim measures them after the run. It also prints
the values of `.op`, `.tf`, `.pz`, `.sens` and `.noise` analyses.

Circuits written for other simulators (one of each to try is in `examples/spice-compat`):

```sh
rsvsim spice chip.sp --compat hspice       # "formulas" in double quotes, HSPICE model libraries
rsvsim spice amp.net --compat ltspice      # LTspice netlist: .tran times without a step, if(), its diodes
rsvsim spice psu.cir --compat pspice
```

`--compat` sets ngspice's `ngbehavior` (which one in a `.spiceinit` file overrides) and changes what ngspice does not
read in a copy of the circuit, line by line, and shows each change. Files that the circuit includes are not changed.
What has no counterpart is named when ngspice stops at it: sweeps (`.step`; use `rsvsim sweep`) and series resistance
in a capacitor (`Rser=`). Encrypted models and Spectre circuits do not run.

Without `.save` lines ngspice saves every node. `--save "v(out)" --save "i(v1)"` saves only these, and the signals of
the `.meas` lines and of `--plot`.

### Waveform window

The window has a menu bar: File (Open…, Compare with…, Load log…, Save/Load session, Save
screenshot… (PNG of the window), Export waves… (a window: format PDF, SVG, EPS (a picture for LaTeX), PS (a page to print), all
vector with real text, or PNG; page for PDF and PS: fit to plot, A4 or Letter, portrait or landscape; range: current view, everything or cursors A–B; show cursors A and B; width; title;
with a preview), Quit), View (zoom, fit horizontal and vertical, zoom back, Analysis and Calculator panels, B lanes), Debug (with `--gui`) and Help
(a keyboard-and-mouse reference, About). ⌘/Ctrl+O opens a file, ⌘/Ctrl+S saves the session.

Each file has a tab, and each analysis of an ngspice raw file (transient, AC, DC) has its own. A tab has its
own windows, zoom and cursors. The left panel lists the files:

- "+ Add files", or dropping files on the window, lists them without changing the plots; `rsvsim-vision a.raw b.raw`
  shows the first and lists the rest;
- click a file, or one of its analyses, to list its signals below it, and again to fold them. Several files can be
  unfolded; nothing is plotted until you pick a signal, which goes to the tab of its file;
- right-click a file: Reload (after another simulation; the tabs keep their signals and zoom) or Remove from the list;
- right-click a tab: Open in a separate window, to see two analyses side by side. Ctrl+Tab goes to the next
  tab, ⌘/Ctrl+W closes one.

Settings (⌘, on macOS in the rsvsim vision menu, Ctrl+, as File ▸ Preferences… elsewhere) pick
the colour theme (Light, the default; Dark; Classic, black as in GTKWave; System, following the
OS) and the icon colour (indigo, the default; teal; light). They are saved in `.rsvsimrc`
(`[vision] theme`, `icon`); `--theme` overrides the theme for one run. The logos are in
`assets/logo/`.

On macOS the menus are in the menu bar at the top of the screen (with the usual application
and Window menus; `RSVSIM_VISION_MENU=window` keeps them in the window); on Linux and Windows
they are at the top of the window. Help and About open as windows of their own; the debug panel and the Analysis panel can too
(the small icon in the panel's corner; it, or closing the window, puts the panel back).

`rsvsim vision [FILE] [--add SIGNAL]...` opens the `rsvsim-vision` window (it ships next to
`rsvsim`) on a VCD, FST, CSV or ngspice raw file, by default the newest trace in the project:

- a signal tree with a search box (double-click a signal or scope to add it);
- digital lanes (x red, z amber), buses with values, analog curves; right-click a name for
  hex/dec/bin/analog, colour, order and groups;
- analog signals share the window's height, each with a value axis. Drag a signal's name onto
  another to merge them: curves of the same unit share an axis, another unit gets its own.
  "Merge" and "Split" in the toolbar do it for all. Digital signals keep rows of their own;
- drag the line right of the names to change the width of their column; double-click it to fit the names.
  Each window has its own; the last one set is remembered for new windows (`vision.names` in `.rsvsimrc`);
- the line at the top of each window of an ngspice raw file names the analysis and when it ran;
- the overview at the right end of the toolbar shows the selected signal over the whole run: drag an edge of its
  frame to choose the visible part, or the frame to move it; double-click shows everything;
- drag the edge between two rows to change their height; double-click it, or `Shift+F` ("Fit vertical"), for equal heights;
- "+ Window" adds a window (up to 16), or drag a name to the right edge. Windows have equal size, in two columns,
  and are independent: each has its own zoom, cursors and way of drawing. Click one to frame it: the toolbar,
  the menus, the keys, the overview and Export are for the framed window. Drag names between windows; the cross
  closes one with its signals. A signal can be in several windows: double-click it in the list for the framed one,
  or drag it from the list;
- `Auto | Analog | Digital` in the toolbar: Auto draws voltages, currents and other real values
  as panels and logic as digital lanes; Analog draws everything as curves; Digital keeps
  compact rows;
- drag across the waves to zoom to that range (as in GTKWave), `B` to zoom back; Ctrl/Cmd +
  wheel or pinch to zoom; middle-drag, Alt+drag or Shift+wheel to pan; `F` to show the whole time range ("Fit horizontal");
- click = cursor A, Shift+click = cursor B (they snap to edges). Each window has its own; the status bar and
  the calculator use those of the framed one; right-click the waves for a
  menu (cursor A/B here, zoom here, fit horizontal or vertical, zoom back, the lane's format/colour/order, export); the status bar shows
  Δt and 1/Δt, the name column the values at A; `N`/`P` jump to the next/previous edge;
- **Measure** in the toolbar (`M`; `Esc` leaves it) measures at the mouse: rise or fall time (10 % to 90 %) with the
  slew rate, pulse width, period with frequency and duty cycle, or two points, also on two signals. Click keeps a
  measurement on the waves; right-click it to copy the value, to copy it as an ngspice `.meas` line, or to remove it.
  "Table of values" lists every signal at A and B, its slope, minimum, maximum, average and RMS, and all measurements;
- right-click an analog panel for "Horizontal cursor here", and drag the line to move it;
- "Save session" writes `FILE.vision.toml` (lanes, panels, styles, window, cursors, measurements), loaded
  automatically next time.

The "Analysis" button opens a side panel:

- search: jump to where a condition such as `q == 5 && valid` next becomes true;
- glitches: mark pulses shorter than a width on the selected lane;
- compare: open a second run (`--compare other.vcd`); differing ranges are shaded red and
  "B lanes" show the other run under each lane (signals match by name, `tb.x` finds `top.x`);
- log markers: a simulation log (`--log run.log`, e.g. `rsvsim run 2>&1 | tee run.log`) puts
  warnings and errors on the ruler.

Sessions also save the derived lanes, the compared file and the log.

DC and AC analyses open in a sweep view: stacked panels over the swept quantity (log
frequency axis for AC, one curve per outer value with a legend for DC), cursors A/B with every
curve's value, the overview of the whole sweep in the toolbar, B/A in decades and octaves on a log axis; drag to zoom, `B` to go back. AC starts with the output's dB and
phase; double-click a vector to add it, right-click for dB/phase/magnitude/real/imaginary.
`--analysis ac|dc|tran`, or its number in the file, picks the one to open first.
`--cursors 25ns,65ns` (or `1k,1MEG`) places the cursors, `--screenshot out.png` saves the window and quits.
On Linux the window needs X11 or Wayland (any desktop has them); `rsvsim` itself doesn't.

### MCP server

Claude Code and other MCP clients can use rsvsim in two ways:

- **Commands**: `claude mcp add rsvsim --scope user -- rsvsim mcp`. The tool `run_command` runs any rsvsim command in
  the folder it is given and returns the output. Commands that wait for you or never end are refused (`config edit`,
  `--watch`).
- **Your window**: `claude mcp add rsvsim-window --scope user -- rsvsim mcp --attach`. The client works in the
  rsvsim-vision window you have open, and you see every change. Start the server first: File ▸ MCP Server ▸ Start
  (leave Port empty, or choose one), or open the window with `rsvsim vision --mcp-serve` or
  `rsvsim debug --gui --mcp-serve` (`--mcp-serve=8123` for a fixed port). With several windows, the one started last
  is used; `--attach rsvsim-vision-<pid>` chooses one.

| Tool in the window | |
|---|---|
| `vision_status`, `list_signals`, `window_image` | what is open and shown; a picture of the window |
| `open_file`, `show_tab` | files and tabs; a file that is open is read again |
| `add_signals`, `remove_signals`, `zoom`, `set_cursors` | what the window shows |
| `read_values`, `calculate` | values at a time; the calculator |
| `compare_file`, `export_waves`, `run_menu` | compare two runs; write a plot or its numbers; any other menu entry |
| `debug_command` | the debugger's console (`rsvsim debug --gui`) |
| `run_command` | any rsvsim command, apart from the window |

The window's server is off until you start it, listens on 127.0.0.1 only, and takes one client at a time. A client
needs the token in `~/.rsvsim/mcp`, which only you can read and which is deleted when the server stops. A client that
has it can run rsvsim commands as you. No picture can be taken while the window is minimized.

### Rust tests

The `rsvsim` library (forked from [Marlin](https://github.com/ethanuppal/marlin)) turns HDL
modules into Rust structs (`#[verilog(src = "...", name = "...")]`); `rsvsim test` runs
`cargo test` for them. `rsvsim::random` (feature `random`) runs random input sequences and
shrinks a failure to the shortest failing case.

## Build

```sh
cargo build
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features          # RSVSIM_REQUIRE_VERILATOR=1 makes missing Verilator an error
cargo run -p rsvsim-cli -- --help
```

A tag `vX.Y.Z` (matching the version in `Cargo.toml`) builds release archives for Linux
x86_64, macOS arm64/x86_64 and Windows x86_64 (`.github/workflows/release.yml`).

Icons: `assets/icons/` holds `rsvsim-vision.icns` (macOS app) and `rsvsim-vision.ico` /
`rsvsim.ico` (put into the Windows `.exe`s by each crate's `build.rs`), drawn from the indigo
logos in `assets/logo/`. After changing a logo run `cargo run -p rsvsim-vision --example icons`
(a test fails while they differ). `bash scripts/macos_app.sh target/release/rsvsim-vision dist`
makes `dist/rsvsim-vision.app`.

## Licence

Mozilla Public License 2.0 (`LICENSE`). The crates forked from Marlin 0.21.1
(`rsvsim-verilator*`, `rsvsim-verilog*`, `rsvsim`) are copyright Ethan Uppal, and every changed
file says so in its header. `THIRD_PARTY.md` lists the crates in the binary and their licences.
Verilator (LGPL-3.0 / Artistic-2.0) and the C++ compiler are separate programs that rsvsim runs;
they are not included.
