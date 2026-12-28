<p align="center">
  <img src="assets/logo/rsvsim-indigo.svg" width="110" alt="rSVsim logo: a chip with a clock waveform">
  <img src="assets/logo/rsvsim-vision-indigo.svg" width="110" alt="rSVsim vision logo: an eye with a waveform">
</p>

<h1 align="center">rSVsim</h1>

<p align="center"><b>Simulate, debug and plot Verilog/SystemVerilog with one command.</b><br>
Powered by <a href="https://verilator.org">Verilator</a>. Windows, Linux and macOS.</p>

![A counter simulated and plotted with rSVsim](assets/images/counter.png)

## Quick start

**1. Install rSVsim.**

macOS and Linux (x86_64, Ubuntu 22.04 or newer):

```sh
{ curl -fsSL https://github.com/GalaxyGroot/rSVsim/releases/latest/download/install.sh 2>/dev/null || wget -qO- https://github.com/GalaxyGroot/rSVsim/releases/latest/download/install.sh; } | sh
```

Run it again to update. It needs no `sudo`: everything goes into your home folder.

Windows: download the `.zip` from
[Releases](https://github.com/GalaxyGroot/rSVsim/releases), unpack it and add the folder to
your PATH.

**2. Get Verilator, once.** rSVsim runs [Verilator](https://verilator.org), which is a separate
program. This installs it with a C++ compiler, and ends with a small test simulation:

```sh
rsvsim setup --install
```

It shows the commands and asks before it runs them.

![rsvsim setup --install once, with or without --docker, then rsvsim run and rsvsim vision](assets/images/setup.svg)

| System | What it does |
|---|---|
| Ubuntu 22.04 to 26.04, Debian 12 and 13 | their own Verilator is too old, so it builds 5.054 in `~/.local/opt/verilator` (5 to 20 minutes, once) |
| Newer Ubuntu, Fedora, Arch | installs the system's package |
| macOS | installs Apple's command line tools and, with [Homebrew](https://brew.sh), Verilator |
| Windows | installs [MSYS2](https://www.msys2.org) and Verilator in it |

**Prefer Docker?** `rsvsim setup --install --docker` runs Verilator in its official
[image](https://hub.docker.com/r/verilator/verilator) (about 250 MB) instead.

<details><summary>You already have Verilator, or want to install it yourself</summary>

- rSVsim needs Verilator 5.036 or newer and a C++20 compiler (`g++` 10+ or `clang++`; on Windows
  MSYS2 UCRT64's `g++`). `rsvsim setup` finds them and saves their paths in `~/.rsvsimrc`; it
  installs nothing.
- Verilator in an unusual folder: `rsvsim config set tools.verilator /path/to/bin/verilator`
- Docker is already there: `rsvsim config set build.backend docker`. Another version of the image:
  `rsvsim config set docker.image verilator/verilator:<version>`

</details>

**3. Try the example.** No files needed:

```sh
rsvsim run --example                    # writes a small counter project to ./counter, prints PASS
cd counter
rsvsim vision                           # explore the waves in a window
rsvsim plot clk rst q q:analog -o q.png # the picture above
```

Change `rtl/counter.sv` or `tb/tb_counter.sv` and use `rsvsim run` to simulate again. The same
files are in the package, in `examples/counter`.

`rsvsim` is the command-line tool; `rsvsim-vision` is the waveform window. You can also
double-click `rsvsim-vision` and use **File ▸ Open** for a `.vcd`, `.fst`, `.csv` or ngspice
`.raw` file.

**4. Run your own design.** In the folder with your `.sv` files:

```sh
rsvsim init
rsvsim run
```

Something missing? `rsvsim doctor` tells you what, and how to fix it.

<details><summary>Install by hand, or remove</summary>

- **By hand:** unpack the archive from
  [Releases](https://github.com/GalaxyGroot/rSVsim/releases) and add its folder to your PATH.
- **Remove:** delete `~/.local/opt/rSVsim`, `~/.local/bin/rsvsim` and
  `~/.local/bin/rsvsim-vision`, and on macOS `~/Applications/rsvsim-vision.app`, on Linux
  `~/.local/share/applications/rsvsim-vision.desktop`. Your settings are in `~/.rsvsimrc`.
- Linux needs glibc 2.35 or newer (Ubuntu 22.04, Debian 12).

</details>

## Main features

| Command | What you get |
|---|---|
| `rsvsim run --watch` | build and run, again on every save |
| `rsvsim lint` | readable errors with hints |
| `rsvsim test-sv` | all testbenches in parallel, with JUnit reports for CI |
| `rsvsim cov` | a coverage summary |
| `rsvsim debug` | breakpoints, stepping, and even stepping back |
| `rsvsim vision` | a waveform window: digital and analog plots, merge, zoom, cursors, compare two runs |
| `rsvsim plot` | waveforms as PNG, SVG, PDF or HTML |
| `rsvsim calc` | a calculator for signals: RMS, frequency, rise time, delay and more |
| `rsvsim spice` | run ngspice circuits and plot the results |
| `rsvsim mcp` | an MCP server: Claude Code and other AI tools run the commands and work in the waveform window |

You can also test your HDL modules from Rust.

## Learn more

- `rsvsim help`, or `rsvsim help <command>` for examples
- [Guide](https://github.com/GalaxyGroot/rSVsim/blob/main/docs/guide.md): every feature in detail, and building from source
- [Changelog](CHANGELOG.md)

On macOS, the first time you open `rsvsim-vision.app`, right-click it and choose Open.

## Licence

[MPL-2.0](LICENSE). The Rust testing library is based on
[Marlin](https://github.com/ethanuppal/marlin) by Ethan Uppal. Other components:
[THIRD_PARTY.md](THIRD_PARTY.md).
