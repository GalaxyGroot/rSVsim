//! DC and AC plots against real ngspice (P8e). Runs only when
//! `RSVSIM_TEST_NGSPICE=/path/to/ngspice` is set; the expected numbers are
//! ngspice's own `.meas` results for the same circuits (ngspice-30).

use std::{collections::HashMap, path::Path, process::Command};

use rsvsim_wave::{
    raw,
    sweep::{Value, evaluate},
    xy::XyPlot,
};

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
    // (ngspice-47 gives 3.70331e-04 and 1.46948e-02)
    // .meas dc is_at FIND i(vs) AT=1 -> 3.702928e-04 (first curve)
    close(s.curves[0].at(1.0, false).unwrap(), 3.702928e-4, 5e-4);
    // .meas dc is_max max i(vs) -> 1.469696e-02 at 3.5 (last curve)
    let last = s.curves[6].points.last().unwrap();
    close(last.0, 3.5, 1e-9);
    close(last.1, 1.469696e-2, 5e-4);
}

/// ngspice's own `.meas` results of a netlist.
fn meas(ng: &str, dir: &Path, net: &str) -> HashMap<String, f64> {
    let cir = dir.join("meas.cir");
    std::fs::write(&cir, net).unwrap();
    let o = Command::new(ng).arg("-b").arg(&cir).output().unwrap();
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .filter_map(|l| {
            let (name, v) = l.split_once('=')?;
            let v = v.split_whitespace().next()?.parse().ok()?;
            Some((name.trim().to_string(), v))
        })
        .collect()
}

/// `text` on the first curve.
fn calc(p: &XyPlot, text: &str) -> f64 {
    let e = evaluate(p, text, &HashMap::new()).unwrap();
    match e.rows.into_iter().next().unwrap().result.unwrap() {
        Value::Number(n) => n.value,
        v => panic!("{text}: {v:?}"),
    }
}

#[test]
fn ac_measurements_match_ngspice() {
    let Some(ng) = ngspice() else { return };
    let d = tempfile::tempdir().unwrap();
    // 80 dB, poles at 1 kHz, 5 MHz and 20 MHz
    let net = "* amplifier\nvin in 0 dc 0 ac 1\n\
        e1 a 0 in 0 1e4\nr1 a b 1k\nc1 b 0 159.1549n\n\
        e2 c 0 b 0 1\nr2 c d 1k\nc2 d 0 31.83099p\n\
        e3 e 0 d 0 1\nr3 e out 1k\nc3 out 0 7.957747p\n\
        .ac dec 100 1 1g\n";
    let want = meas(
        &ng,
        d.path(),
        &format!(
            "{net}.save v(in) v(out)\n.meas ac bw3 WHEN vdb(out)=77 FALL=1\n\
             .meas ac ugf WHEN vdb(out)=0 FALL=1\n\
             .meas ac ph FIND vp(out) WHEN vdb(out)=0 FALL=1\n\
             .meas ac gm FIND vdb(out) WHEN vp(out)=-3.14159265 FALL=1\n\
             .end\n"
        ),
    );
    let plots = run(&ng, d.path(), "amp", &format!("{net}.end\n"), false);
    let p = XyPlot::from_raw(&plots[0]);
    close(calc(&p, "bw(v(out), 3)"), want["bw3"], 1e-3);
    close(calc(&p, "ugf(v(out))"), want["ugf"], 1e-3);
    let pm = 180.0 + want["ph"].to_degrees();
    close(calc(&p, "pm(v(out)/v(in))"), pm, 1e-2);
    // where all three phases add up to -180 degrees, by hand:
    // f^2 = p1 p2 + p2 p3 + p1 p3
    let (p1, p2, p3) = (1e3f64, 5e6f64, 20e6f64);
    let f = (p1 * p2 + p2 * p3 + p1 * p3).sqrt();
    let h = [p1, p2, p3]
        .iter()
        .fold(1e4, |h, p| h / (1.0 + (f / p).powi(2)).sqrt());
    close(calc(&p, "gm(v(out))"), -20.0 * h.log10(), 1e-2);
}

#[test]
fn dc_measurements_match_ngspice() {
    let Some(ng) = ngspice() else { return };
    let d = tempfile::tempdir().unwrap();
    let net = "* inverter\nvdd vdd 0 1.8\nvin in 0 0\n\
        mp out in vdd vdd pm w=2u l=1u\nmn out in 0 0 nm w=1u l=1u\n\
        .model nm nmos level=1 vto=0.4 kp=200u lambda=0.1\n\
        .model pm pmos level=1 vto=-0.4 kp=80u lambda=0.1\n\
        .dc vin 0 1.8 1m\n";
    let want = meas(
        &ng,
        d.path(),
        &format!(
            "{net}.meas dc trip WHEN v(out)=v(in)\n\
             .meas dc mid WHEN v(out)=0.9\n\
             .meas dc at FIND v(out) AT=0.7\n\
             .meas dc top MAX v(out)\n.end\n"
        ),
    );
    let plots = run(&ng, d.path(), "inv", &format!("{net}.end\n"), false);
    let p = XyPlot::from_raw(&plots[0]);
    close(calc(&p, "trip(v(out))"), want["trip"], 1e-4);
    close(calc(&p, "cross(v(out), 0.9)"), want["mid"], 1e-4);
    close(calc(&p, "value(v(out), 0.7)"), want["at"], 1e-4);
    close(calc(&p, "ymax(v(out))"), want["top"], 1e-4);
    for f in [
        "maxslope", "swing", "vil", "vih", "vol", "voh", "nml", "nmh",
    ] {
        println!("{f} = {}", calc(&p, &format!("{f}(v(out))")));
    }
}

/// Our results for the `.meas` lines of a netlist against ngspice's own.
fn same_meas(
    ng: &str,
    net: &str,
    kind: rsvsim_wave::spice_meas::Kind,
    save: &str,
) {
    let d = tempfile::tempdir().unwrap();
    let want = meas(ng, d.path(), &format!("{net}{save}.end\n"));
    let plots = run(ng, d.path(), "m", &format!("{net}.end\n"), false);
    let p = XyPlot::from_raw(&plots[0]);
    let n = rsvsim_wave::spice_meas::Netlist::parse(net).unwrap();
    let got = n.run(kind, &|name| p.meas_points(name, 0));
    assert!(!got.is_empty());
    for (s, r) in got {
        let r = r.unwrap_or_else(|e| panic!("{}: {e}", s.name)).value;
        let w = *want
            .get(&s.name)
            .unwrap_or_else(|| panic!("ngspice: no {}: {want:?}", s.name));
        assert!(
            (r - w).abs() <= 2e-3 * w.abs() + 1e-12,
            "{}: got {r}, ngspice {w}",
            s.name
        );
    }
}

#[test]
fn meas_lines_on_a_saved_run_match_ngspice() {
    let Some(ng) = ngspice() else { return };
    use rsvsim_wave::spice_meas::Kind;
    same_meas(
        &ng,
        "* rc\n.param vdd=2\nv1 in 0 pulse(0 2 1u 10n 10n 5u 10u)\nr1 in out 1k\n\
         c1 out 0 1n\n.tran 10n 30u 0 10n\n\
         .meas tran tr TRIG v(out) VAL=0.2 RISE=1 TARG v(out) VAL=1.8 RISE=1\n\
         .meas tran tf trig v(out) val=1.8 fall=last targ v(out) val=0.2 fall=last\n\
         .meas tran dly TRIG v(in) VAL='vdd/2' RISE=2 TARG v(out) VAL='vdd/2' RISE=2\n\
         .meas tran cnt trig at=2u targ v(out) val=1 cross=3\n\
         .meas tran late trig v(in) val=1 td=8u rise=1 targ v(in) val=1 td=12u rise=1\n\
         .meas tran wh WHEN v(out)=1 CROSS=2\n\
         .meas tran at FIND v(out) AT=2u\n\
         .meas tran fw FIND v(in) WHEN v(out)=0.5 FALL=2\n\
         .meas tran a AVG v(out) FROM=10u TO=20u\n\
         .meas tran r RMS v(out) FROM=10u TO=20u\n\
         .meas tran i INTEG i(v1) FROM=1u TO=3u\n\
         .meas tran mx MAX v(out) FROM=1u TO=6u\n\
         .meas tran mn MIN i(v1)\n\
         .meas tran p PP v(out)\n\
         .meas tran half PARAM='tr/2 + vdd'\n",
        Kind::Tran,
        "",
    );
    same_meas(
        &ng,
        "* amplifier\nvin in 0 dc 0 ac 1\ne1 a 0 in 0 1e4\nr1 a b 1k\n\
         c1 b 0 159.1549n\ne2 c 0 b 0 1\nr2 c out 1k\nc2 out 0 31.83099p\n\
         .ac dec 100 1 1g\n\
         .meas ac ugf WHEN vdb(out)=0 FALL=1\n\
         .meas ac ph FIND vp(out) WHEN vdb(out)=0\n\
         .meas ac re FIND v(out) AT=1k\n\
         .meas ac im FIND vi(out) AT=1k\n\
         .meas ac top MAX vm(out)\n",
        Kind::Ac,
        ".save v(in) v(out)\n",
    );
    same_meas(
        &ng,
        "* diode\nv1 a 0 0\nr1 a k 1k\nd1 k 0 dm\n.model dm d is=1e-14\n\
         .dc v1 0 2 10m\n\
         .meas dc on WHEN v(k)=0.6\n\
         .meas dc cur FIND i(v1) AT=1.5\n\
         .meas dc av AVG v(k) FROM=1 TO=2\n",
        Kind::Dc,
        "",
    );
}

#[test]
fn ngspice_plays_exported_sources_back() {
    let Some(ng) = ngspice() else { return };
    use rsvsim_wave::{Sig, Val, compare, data};
    let d = tempfile::tempdir().unwrap();
    let net = "* rc\nv1 in 0 pulse(0 2 1u 10n 10n 5u 10u)\nr1 in out 1k\n\
               c1 out 0 1n\n.tran 10n 30u 0 20n\n.end\n";
    let sigs = run(&ng, d.path(), "a", net, false)[0].signals();
    let out = sigs.iter().find(|s| s.name == "v(out)").unwrap().clone();
    let us = 10u128.pow(15);
    let bus = Sig {
        name: "tb.q".into(),
        changes: vec![
            (0, Val::Bits("01".into())),
            (5 * us, Val::Bits("10".into())),
        ]
        .into(),
        linear: false,
    };
    let (text, notes) =
        data::pwl(&[out.clone(), bus], (0, 30 * us), data::Levels::default())
            .unwrap();
    assert!(notes.is_empty());
    std::fs::write(d.path().join("w.pwl"), text).unwrap();
    let net = "* play\n.include w.pwl\nr1 out 0 1k\nr2 tb_q_0 0 1k\n\
               r3 tb_q_1 0 1k\n.tran 10n 30u 0 20n\n.end\n";
    let back = run(&ng, d.path(), "b", net, false)[0].signals();
    let find = |n: &str| back.iter().find(|s| s.name == n).unwrap();
    let tol = compare::Tolerance::parse("2mV", 0).unwrap();
    let r = compare::differences(&out, find("v(out)"), (0, 30 * us), &tol);
    assert!(r.is_empty(), "{r:?}");
    let at = |n: &str, t| rsvsim_wave::plot::value_at(find(n), t).unwrap();
    assert!(at("v(tb_q_0)", 2 * us) > 0.99 && at("v(tb_q_1)", 2 * us) < 0.01);
    assert!(at("v(tb_q_0)", 9 * us) < 0.01 && at("v(tb_q_1)", 9 * us) > 0.99);
}

#[test]
fn distortion_matches_ngspice_fourier() {
    let Some(ng) = ngspice() else { return };
    let d = tempfile::tempdir().unwrap();
    let cir = d.path().join("clip.cir");
    std::fs::write(
        &cir,
        "* diode clipper\nv1 in 0 sin(0.2 1 1k)\nr1 in out 1k\n\
         d1 out 0 dm\n.model dm d\n.tran 2u 5m 0 2u\n.control\nrun\n\
         fourier 1k v(out)\nwrite clip.raw\n.endc\n.end\n",
    )
    .unwrap();
    let o = Command::new(ng)
        .current_dir(d.path())
        .args(["-b", "clip.cir"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&o.stdout);
    let number = |after: &str| -> f64 {
        let t = text.split_once(after).unwrap_or_else(|| panic!("{text}")).1;
        let t = t.trim_start_matches([':', ' ']);
        let end = t.find([' ', ',', '%']).unwrap();
        t[..end].parse().unwrap()
    };
    let plots =
        raw::parse(&std::fs::read(d.path().join("clip.raw")).unwrap()).unwrap();
    let sigs = plots[0].signals();
    let out = sigs.iter().find(|s| s.name == "v(out)").unwrap();
    let end = out.changes.last().unwrap().0;
    let o = rsvsim_wave::spectrum::Options {
        freq: Some(1e3),
        ..Default::default()
    };
    let s =
        rsvsim_wave::spectrum::of_signal(out, (end * 4 / 5, end), &o).unwrap();
    let r = s.reading.unwrap();
    close(100.0 * r.thd, number("THD"), 5e-3);
    assert!(r.harmonics.len() == 8);
}
