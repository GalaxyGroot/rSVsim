//! DC and AC plots against real ngspice (P8e). Runs only when
//! `RSVSIM_TEST_NGSPICE=/path/to/ngspice` is set; the expected numbers are
//! ngspice's own `.meas` results for the same circuits (ngspice-30).

use std::{path::Path, process::Command};

use rsvsim_wave::{raw, xy::XyPlot};

fn ngspice() -> Option<String> {
    std::env::var("RSVSIM_TEST_NGSPICE")
        .ok()
        .filter(|p| Path::new(p).is_file())
}

fn run(
    ng: &str,
    dir: &Path,
    name: &str,
    netlist: &str,
    ascii: bool,
) -> Vec<raw::RawPlot> {
    let cir = dir.join(format!("{name}.cir"));
    let out = dir.join(format!("{name}.raw"));
    std::fs::write(&cir, netlist).unwrap();
    let mut c = Command::new(ng);
    c.arg("-b").arg("-r").arg(&out).arg(&cir);
    if ascii {
        c.env("SPICE_ASCIIRAWFILE", "1");
    }
    let o = c.output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    raw::parse(&std::fs::read(&out).unwrap()).unwrap()
}

fn close(got: f64, want: f64, rel: f64) {
    assert!(
        (got - want).abs() <= rel * want.abs(),
        "got {got}, want {want} (±{}%)",
        rel * 100.0
    );
}

#[test]
fn ac_band_pass_matches_ngspice_meas() {
    let Some(ng) = ngspice() else { return };
    let d = tempfile::tempdir().unwrap();
    let net = "* rc band pass\nvin in 0 dc 0 ac 1\nR1 in mid 1k\nC1 mid 0 1n\nC2 mid out 500p\n\
               R2 out 0 1k\n.ac dec 10 1k 10meg\n.end\n";
    for ascii in [false, true] {
        let name = if ascii { "ac_a" } else { "ac_b" };
        let plots = run(&ng, d.path(), name, net, ascii);
        let p = XyPlot::from_raw(
            rsvsim_wave::xy::pick(&plots, Some("ac")).unwrap(),
        );
        assert!(p.log_x && p.complex);
        let m = p.series("vm(out)").unwrap();
        let c = &m.curves[0];
        // .meas ac vout_atm FIND vm(out) AT=1MEG -> 1.392389e-01
        close(c.at(1e6, true).unwrap(), 0.1392389, 1e-4);
        // .meas ac vout_atd FIND vdb(out) AT=1MEG -> -1.712479e+01
        let db = p.series("vdb(out)").unwrap().curves[0]
            .at(1e6, true)
            .unwrap();
        close(db, -17.12479, 1e-4);
        // .meas ac vout_atp FIND vp(out) AT=1MEG -> -9.800808e-01 rad
        let ph = p.series("vp(out)").unwrap().curves[0]
            .at(1e6, true)
            .unwrap();
        close(ph.to_radians(), -0.9800808, 1e-4);
        // ngspice's .meas reads v(out) of an AC run as its real part:
        // vout_at FIND v(out) AT=1MEG -> 7.754983e-02 (= vout_atr)
        let re = p.series("vr(out)").unwrap();
        close(re.curves[0].at(1e6, true).unwrap(), 0.07754983, 1e-4);
        // .meas ac vout_max max v(out) -> 2.484973e-01 at 2.511886e+05
        let (fmax, vmax) = re.curves[0]
            .points
            .iter()
            .copied()
            .fold((0.0, f64::MIN), |a, p| if p.1 > a.1 { p } else { a });
        close(vmax, 0.2484973, 1e-5);
        close(fmax, 2.511886e5, 1e-5);
    }
}

#[test]
fn dc_nmos_family_matches_ngspice_meas() {
    let Some(ng) = ngspice() else { return };
    let d = tempfile::tempdir().unwrap();
    let net = "* nmos id-vd\nm1 d g s b nch L=0.6u W=10.0u\nvgs g 0 3.5\nvds d 0 3.5\n\
               vs s 0 dc 0\nvb b 0 dc 0\n.dc vds 0 3.5 0.05 vgs 0.5 3.5 0.5\n\
               .model nch.1 nmos ( version=4.7 level=54 lmin=0.1u lmax=20u wmin=0.1u wmax=10u )\n\
               .model nch.2 nmos ( version=4.7 level=54 lmin=0.1u lmax=20u wmin=10u wmax=100u )\n\
               .end\n";
    let plots = run(&ng, d.path(), "dc", net, false);
    let p = XyPlot::from_raw(rsvsim_wave::xy::pick(&plots, None).unwrap());
    let s = p.series("i(vs)").unwrap();
    let labels: Vec<String> =
        s.curves.iter().map(|c| c.label.clone().unwrap()).collect();
    assert_eq!(labels.len(), 7);
    assert_eq!(labels[0], "v(g)=500 mV");
    assert_eq!(labels[6], "v(g)=3.5 V");
    // .meas dc is_at FIND i(vs) AT=1 -> 3.702928e-04 (first curve)
    close(s.curves[0].at(1.0, false).unwrap(), 3.702928e-4, 1e-5);
    // .meas dc is_max max i(vs) -> 1.469696e-02 at 3.5 (last curve)
    let last = s.curves[6].points.last().unwrap();
    close(last.0, 3.5, 1e-9);
    close(last.1, 1.469696e-2, 1e-5);
}
