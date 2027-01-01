//! Circuits written for other simulators (`rsvsim spice --compat`), and
//! `.save` lines (`--save`): what ngspice needs is changed in a copy of the
//! circuit, line by line, and every change is reported.

use clap::ValueEnum;
use rsvsim_wave::xy::parse_si;

/// The simulator a circuit was written for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Compat {
    Hspice,
    Ltspice,
    Pspice,
}

impl Compat {
    pub fn name(self) -> &'static str {
        match self {
            Compat::Hspice => "hspice",
            Compat::Ltspice => "ltspice",
            Compat::Pspice => "pspice",
        }
    }

    /// ngspice's `ngbehavior`, for the whole circuit.
    pub fn mode(self) -> &'static str {
        match self {
            Compat::Hspice => "hsa",
            Compat::Ltspice => "ltpsa",
            Compat::Pspice => "psa",
        }
    }

    /// How ngspice's log names the mode.
    fn in_log(self) -> &'static str {
        match self {
            Compat::Hspice => "hs a",
            Compat::Ltspice => "ps lt a",
            Compat::Pspice => "ps a",
        }
    }
}

/// The text of a circuit: UTF-8, UTF-16 (LTspice) or Latin-1.
pub fn decode(bytes: &[u8]) -> String {
    let wide = |b: &[u8], unit: fn([u8; 2]) -> u16| {
        let u: Vec<u16> =
            b.as_chunks::<2>().0.iter().map(|c| unit(*c)).collect();
        String::from_utf16_lossy(&u)
    };
    match bytes {
        [0xff, 0xfe, rest @ ..] => wide(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => wide(rest, u16::from_be_bytes),
        [_, 0, ..] => wide(bytes, u16::from_le_bytes),
        _ => match std::str::from_utf8(bytes) {
            Ok(t) => t.trim_start_matches('\u{feff}').to_string(),
            Err(_) => bytes.iter().map(|b| char::from(*b)).collect(),
        },
    }
}

/// A line of a circuit that is neither its title, nor a comment, nor in a
/// `.control` block. `head`: the first word of the statement it belongs to.
struct Line<'a> {
    at: usize,
    text: &'a str,
    head: String,
}

fn lines(text: &str) -> Vec<Line<'_>> {
    let mut head = String::new();
    let mut control = false;
    let mut out = Vec::new();
    for (at, text) in text.lines().enumerate().skip(1) {
        let t = text.trim_start();
        if t.is_empty() || t.starts_with(['*', '$', '#', ';']) {
            continue;
        }
        if !t.starts_with('+') {
            let first = t.split_whitespace().next().unwrap_or("");
            head = first.to_ascii_lowercase();
        }
        match head.as_str() {
            ".control" => control = true,
            ".endc" => control = false,
            _ if control => {}
            _ => out.push(Line {
                at,
                text,
                head: head.clone(),
            }),
        }
    }
    out
}

/// A circuit changed for ngspice, and what was changed.
pub struct Changed {
    pub text: String,
    pub notes: Vec<String>,
}

/// `text` as ngspice can read it. Lines keep their numbers.
pub fn translate(text: &str, compat: Compat) -> Changed {
    let mut all: Vec<String> = text.lines().map(String::from).collect();
    let mut notes = Vec::new();
    for l in lines(text) {
        let new = match compat {
            Compat::Hspice => single_quotes(&l),
            Compat::Ltspice => tran(&l, &mut notes),
            Compat::Pspice => None,
        };
        if let Some(new) = new {
            notes.push(format!(
                "line {}: `{}` -> `{}`",
                l.at + 1,
                l.text.trim(),
                new.trim()
            ));
            all[l.at] = new;
        }
    }
    Changed {
        text: all.join("\n") + "\n",
        notes,
    }
}

/// `w="2*wn"` as `w='2*wn'`: ngspice takes only the second for a formula.
fn single_quotes(l: &Line) -> Option<String> {
    let names = [".inc", ".lib", ".title", ".hdl", ".load", ".option"];
    let file = names.iter().any(|n| l.head.starts_with(n));
    let pairs = l.text.matches('"').count();
    (!file && pairs > 0 && pairs.is_multiple_of(2) && !l.text.contains('\''))
        .then(|| l.text.replace('"', "'"))
}

/// LTspice's `.tran stop` or `.tran 0 stop start max`: ngspice needs a step
/// that is not 0.
fn tran(l: &Line, notes: &mut Vec<String>) -> Option<String> {
    if l.head != ".tran" || l.text.trim_start().starts_with('+') {
        return None;
    }
    let code = l.text.split(';').next().unwrap_or("");
    let is_time = |w: &&str| {
        w.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '.' | '{'))
    };
    let words: Vec<&str> = code.split_whitespace().skip(1).collect();
    let times: Vec<&str> = words.iter().copied().take_while(is_time).collect();
    // `{a + b}` is more than one word
    if times.iter().any(|t| t.contains('{') != t.contains('}')) {
        return None;
    }
    let zero = |t: &str| parse_si(t).is_ok_and(|v| v == 0.0);
    let (stop, start, max) = match times.as_slice() {
        [stop] => (*stop, None, None),
        [step, stop, rest @ ..] if zero(step) => {
            (*stop, rest.first().copied(), rest.get(1).copied())
        }
        _ => return None,
    };
    let bare = |t: &str| t.trim_matches(['{', '}']).to_string();
    let step = match (max.filter(|m| !zero(m)), parse_si(stop)) {
        (Some(m), _) => m.to_string(),
        (None, Ok(s)) => {
            let from = start.and_then(|s| parse_si(s).ok()).unwrap_or(0.0);
            format!("{:e}", (s - from) / 1000.0)
        }
        (None, Err(_)) => format!("{{({})/1000}}", bare(stop)),
    };
    let mut new = format!(".tran {step} {stop}");
    if let Some(s) = start {
        new.push_str(&format!(" {s}"));
        if let Some(m) = max.filter(|m| !zero(m)) {
            new.push_str(&format!(" {m}"));
        }
    }
    for w in words.iter().skip(times.len()) {
        if w.eq_ignore_ascii_case("uic") {
            new.push_str(" uic");
        } else {
            notes.push(format!(
                "line {}: `{w}` is left out: ngspice has nothing like it",
                l.at + 1
            ));
        }
    }
    Some(new)
}

/// What in a circuit ngspice does not read, with a way out.
pub fn hints(text: &str, compat: Option<Compat>) -> Vec<String> {
    let mut out = Vec::new();
    let (mut swept, mut parts, mut foreign) = (false, false, None);
    for l in lines(text) {
        let low = l.text.to_ascii_lowercase();
        let n = l.at + 1;
        let sweep = matches!(l.head.as_str(), ".step" | ".alter" | ".data")
            || (matches!(l.head.as_str(), ".tran" | ".ac" | ".dc")
                && low.split_whitespace().any(|w| w == "sweep"));
        if sweep && !swept {
            swept = true;
            out.push(format!(
                "line {n}: ngspice runs no sweeps from `{}`; take it out and \
                 use `rsvsim sweep CIRCUIT -p NAME=VALUES`",
                l.head
            ));
        }
        let part = l.head.starts_with(['c', 'l', 'v', 'i']);
        let extra = ["rser=", "rpar=", "cpar=", "lser="]
            .into_iter()
            .find(|k| low.replace(" =", "=").contains(k));
        if let (true, Some(k), false) = (part, extra, parts) {
            parts = true;
            out.push(format!(
                "line {n}: ngspice knows no `{k}` at `{}`; add it as a part \
                 of its own",
                l.head
            ));
        }
        let here = if low.starts_with(".backanno") || low.contains("if(") {
            Some(Compat::Ltspice)
        } else if single_quotes(&l).is_some() && low.contains("=\"") {
            Some(Compat::Hspice)
        } else if low.contains("vswitch") || low.contains("params:") {
            Some(Compat::Pspice)
        } else {
            None
        };
        foreign = foreign.or(here.map(|c| (n, c)));
    }
    if let (None, Some((n, c))) = (compat, foreign) {
        out.push(format!(
            "line {n} looks like {0}: try --compat {0}",
            c.name()
        ));
    }
    out
}

/// The line that makes `text` a Spectre circuit, from 1.
pub fn spectre(text: &str) -> Option<usize> {
    let line = text.lines().position(|l| {
        let l = l.to_ascii_lowercase().replace(' ', "");
        l.starts_with("simulatorlang=spectre")
    })?;
    Some(line + 1)
}

/// A note when ngspice ran in another mode than `compat`: a `.spiceinit`
/// that sets one wins.
pub fn other_mode(log: &str, compat: Compat) -> Option<String> {
    let text = log
        .lines()
        .find_map(|l| l.split_once("ompatibility modes selected:"))?
        .1
        .trim();
    (text != compat.in_log()).then(|| {
        format!(
            "ngspice ran in the mode `{text}`, not in the one for {}: a \
             .spiceinit file sets `ngbehavior`; take that line out",
            compat.name()
        )
    })
}

/// The voltages and currents that `text` names: `vp(out)` is `v(out)`.
pub fn vectors(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let low = text.to_ascii_lowercase();
    for (open, _) in low.match_indices('(') {
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let start = low[..open].rfind(|c| !word(c)).map_or(0, |i| {
            i + low[i..].chars().next().map_or(1, char::len_utf8)
        });
        let kind = match &low[start..open] {
            "v" | "vm" | "vp" | "vdb" | "vr" | "vi" => 'v',
            "i" | "im" | "ip" | "idb" | "ir" | "ii" => 'i',
            _ => continue,
        };
        let Some(len) = low[open..].find(')') else {
            continue;
        };
        for name in low[open + 1..open + len].split(',').map(str::trim) {
            let v = format!("{kind}({name})");
            if !name.is_empty() && name != "0" && !out.contains(&v) {
                out.push(v);
            }
        }
    }
    out
}

/// `text` with a `.save` line for `signals` and for what its `.meas` lines
/// read, before its end.
pub fn save(text: &str, signals: &[String]) -> Changed {
    let mut names = signals.to_vec();
    for l in lines(text).iter().filter(|l| l.head.starts_with(".meas")) {
        for v in vectors(l.text) {
            if !names.iter().any(|n| n.eq_ignore_ascii_case(&v)) {
                names.push(v);
            }
        }
    }
    let mut all: Vec<&str> = text.lines().collect();
    let end = all
        .iter()
        .rposition(|l| l.trim().eq_ignore_ascii_case(".end"))
        .unwrap_or(all.len());
    let line = format!(".save {}", names.join(" "));
    all.insert(end.max(1).min(all.len()), &line);
    Changed {
        text: all.join("\n") + "\n",
        notes: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(l: &str, compat: Compat) -> String {
        let c = translate(&format!("title\n{l}\n.end\n"), compat);
        c.text.lines().nth(1).unwrap().to_string()
    }

    #[test]
    fn hspice_formulas_get_single_quotes() {
        let to = |l| line(l, Compat::Hspice);
        assert_eq!(to("m1 d g 0 0 n w=\"2*wn\""), "m1 d g 0 0 n w='2*wn'");
        for same in [
            ".include \"models.sp\"",
            ".lib \"a b.lib\" tt",
            "r1 a 0 'x'",
            "* \"comment\"",
            "r1 a 0 \"x",
        ] {
            assert_eq!(to(same), same);
        }
        let t = "t\n.lib \"a\"\n+ tt\n.control\necho \"x\"\n.endc\n.param a=\"1\"\n";
        let c = translate(t, Compat::Hspice);
        assert_eq!(c.text, t.replace("\"1\"", "'1'"));
        assert_eq!(c.notes, ["line 7: `.param a=\"1\"` -> `.param a='1'`"]);
    }

    #[test]
    fn ltspice_times_get_a_step() {
        for (from, to) in [
            (".tran 2m", ".tran 2e-6 2m"),
            (".tran 0 2m 0 1u", ".tran 1u 2m 0 1u"),
            (".tran 0 2m 1m", ".tran 1e-6 2m 1m"),
            (".tran 0 {T} 0 1n uic", ".tran 1n {T} 0 1n uic"),
            (".tran {2*T}", ".tran {(2*T)/1000} {2*T}"),
            (".tran 0 10m startup ; x", ".tran 1e-5 10m"),
            (".tran 1u 2m", ".tran 1u 2m"),
            (".tran {a + b}", ".tran {a + b}"),
        ] {
            assert_eq!(line(from, Compat::Ltspice), to);
        }
        let c = translate("t\n.tran 1m startup\n", Compat::Ltspice);
        assert!(
            c.notes[0].contains("`startup` is left out"),
            "{:?}",
            c.notes
        );
    }

    #[test]
    fn what_ngspice_cannot_read_is_named() {
        let of = |l: &str, c| hints(&format!("t\n{l}\n"), c).join("|");
        assert!(of(".step param r 1 2 1", None).contains("rsvsim sweep"));
        assert!(of(".tran 1n 1u sweep x 1 2 1", None).contains("rsvsim sweep"));
        assert!(of("C1 a 0 1n Rser=1", None).contains("`rser=` at `c1`"));
        assert!(of(".backanno", None).contains("--compat ltspice"));
        assert!(of("r1 a 0 r=\"x\"", None).contains("--compat hspice"));
        assert_eq!(of(".backanno", Some(Compat::Ltspice)), "");
        assert_eq!(of("r1 a 0 1k\n.tran 1n 1u", None), "");
        assert_eq!(spectre("// x\nsimulator lang = spectre\n"), Some(2));
        assert_eq!(spectre("* x\nr1 a 0 1\n"), None);
    }

    #[test]
    fn a_spiceinit_with_another_mode_is_told() {
        let log = "Note: Compatibility modes selected: hs a\n";
        assert_eq!(other_mode(log, Compat::Hspice), None);
        assert!(other_mode(log, Compat::Ltspice).unwrap().contains("`hs a`"));
        // other versions may say nothing
        assert_eq!(other_mode("", Compat::Ltspice), None);
    }

    #[test]
    fn saved_signals_come_with_those_of_the_measurements() {
        assert_eq!(
            vectors("vp(out) V(a,b)+max(i(v1)) µv(x) v(0)"),
            ["v(out)", "v(a)", "v(b)", "i(v1)", "v(x)"]
        );
        let t = "t\nr1 a 0 1\n.meas tran x MAX v(b) from=1n\n.END\n";
        let c = save(t, &["v(a)".into()]);
        assert_eq!(c.text, t.replace(".END", ".save v(a) v(b)\n.END"));
        // without an end
        assert_eq!(save("t\n", &["a".into()]).text, "t\n.save a\n");
    }

    #[test]
    fn circuits_in_other_encodings() {
        let t = "* µ\nr1 a 0 1µ\n";
        let wide = |le: bool| -> Vec<u8> {
            t.encode_utf16()
                .flat_map(
                    |u| if le { u.to_le_bytes() } else { u.to_be_bytes() },
                )
                .collect()
        };
        assert_eq!(decode(t.as_bytes()), t);
        assert_eq!(decode(&wide(true)), t);
        assert_eq!(decode(&[vec![0xff, 0xfe], wide(true)].concat()), t);
        assert_eq!(decode(&[vec![0xfe, 0xff], wide(false)].concat()), t);
        let latin: Vec<u8> = t.chars().map(|c| c as u8).collect();
        assert_eq!(decode(&latin), t);
    }
}
