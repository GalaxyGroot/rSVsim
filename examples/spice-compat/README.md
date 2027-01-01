# HSPICE, LTspice and PSpice circuits in ngspice

Three small circuits, each written the way one simulator wants it. ngspice stops at all of them as they are; with
`--compat` they run. You need ngspice, on your computer or in Docker (`rsvsim doctor` shows which one is used).

| Folder | Circuit | What only that simulator reads |
|---|---|---|
| `hspice` | CMOS inverter, `inverter.sp` with `models.lib` | formulas in `"double quotes"`, library sections that call each other |
| `ltspice` | half-wave rectifier, `rectifier.net` | `.tran 0 5m 0 1u`, `if()`, a diode with `Ron`/`Roff`/`Vfwd`, `4K7` |
| `pspice` | 12 V to 4.5 V chopper, `chopper.cir` | `VSWITCH`, `PARAMS:`, `TABLE`, `IF()` |

Run each one in its own folder:

```sh
cd hspice
rsvsim spice inverter.sp --compat hspice --vision

cd ../ltspice
rsvsim spice rectifier.net --compat ltspice --vision

cd ../pspice
rsvsim spice chopper.cir --compat pspice --vision
```

rSVsim sets ngspice's own mode for that simulator, and shows the lines it changed in a copy. Then it prints the
circuit's `.meas` results, about:

| Circuit | Results |
|---|---|
| `inverter.sp` | `tphl` 18 ps, `tplh` 20 ps |
| `rectifier.net` | `vpeak` 4.4 V, `ripple` 0.77 V |
| `chopper.cir` | `vout` 4.5 V, `ripple` 31 mV |

More to try:

```sh
rsvsim spice inverter.sp                                  # without --compat: where ngspice stops
rsvsim sweep inverter.sp --compat hspice -p corner=tt,ss,ff -p supply=1.6,1.8
rsvsim sweep rectifier.net --compat ltspice -p c1=1u,2.2u,10u
rsvsim spice chopper.cir --compat pspice --save "v(out)"  # a smaller raw file
rsvsim spice rectifier.net --compat ltspice --plot "v(in)" --plot "v(out)" -o rectifier.png
```

The transistor values in `models.lib` are made up; they are not a real process.
