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

**2. Choose how to simulate.** Verilator is not part of rSVsim, on any system. Use A or B.

**A. Docker, the easiest.** You don't install Verilator or a C++ compiler.

1. Install Docker:

   | System | Install |
   |---|---|
   | Windows, macOS | [Docker Desktop](https://www.docker.com/products/docker-desktop/); keep it running while you simulate |
   | Ubuntu, Debian | `sudo apt install docker.io` and `sudo usermod -aG docker $USER`, then log out and in again |

   (The `docker` group lets you run Docker without `sudo`; its members have root access to the machine.)

2. Tell rSVsim to use it, once:

   ```sh
   rsvsim config set build.backend docker
   ```

The first `rsvsim run` downloads Verilator's official image,
[`verilator/verilator:v5.054`](https://hub.docker.com/r/verilator/verilator) (about 250 MB);
later runs reuse it. For another version:
`rsvsim config set docker.image verilator/verilator:<version>`

**B. Verilator on your machine (5.025 or newer).** Install it with a C++ compiler, then run
`rsvsim setup`. It finds both and saves them in `~/.rsvsimrc`.

| System | Install |
|---|---|
| macOS | `xcode-select --install` and `brew install verilator` |
| Ubuntu 25.04+, Debian 13+ | `sudo apt install verilator g++` |
| Ubuntu 22.04 and 24.04, Debian 12 | rSVsim runs, but their Verilator is too old: use Docker (A) |
| Fedora | `sudo dnf install verilator gcc-c++` |
| Windows | in [MSYS2](https://www.msys2.org) UCRT64: `pacman -S mingw-w64-ucrt-x86_64-verilator mingw-w64-ucrt-x86_64-gcc mingw-w64-ucrt-x86_64-lz4` |

Verilator in an unusual folder? Tell rSVsim where it is:
`rsvsim config set tools.verilator /path/to/bin/verilator`

**3. Run the example.**

```sh
git clone https://github.com/GalaxyGroot/rSVsim
cd rSVsim/examples/counter
rsvsim run                              # prints PASS
rsvsim plot clk rst q q:analog -o q.png # the picture above
rsvsim vision                           # explore the waves in a window
```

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
| `rsvsim spice` | run ngspice circuits and plot the results |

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
