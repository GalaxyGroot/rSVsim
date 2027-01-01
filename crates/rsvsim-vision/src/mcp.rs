//! MCP clients (Claude Code and others) in this window: the server the user
//! starts in File ▸ MCP Server ([`Panel`]), and their tool calls, which run
//! here between frames on what the user sees ([`step`]). The tools are
//! described in `rsvsim-mcp`.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use rsvsim_mcp::remote::{Call, Window};
use rsvsim_mcp::tcp::TcpServer;
use rsvsim_mcp::tools::{
    self, Content, ToolResult, bool_arg, list_arg, str_arg, text,
};
use rsvsim_wave::plot::{Style, resolve_specs};
use rsvsim_wave::xy::{parse_si, si6};
use rsvsim_wave::{Sig, Val, Zs, data, format_time, parse_time};
use serde_json::{Map, Value, json};

use crate::app::App;
use crate::export::{Opts, Range};
use crate::live::Kind as Line;
use crate::model::{Model, View as Zoom, lane_value, style_name};
use crate::native_menu::{Cmd, Entry, Kind, plan};
use crate::tabs::{Shell, View};
use crate::theme::p;
use crate::xyview::{XyApp, value_at, value_text};

type Args = Map<String, Value>;

/// Pictures are made smaller, by a whole factor, to stay below this width.
const PICTURE_WIDTH: usize = 2400;
/// How long a picture of the window may take.
const PICTURE_TIME: Duration = Duration::from_secs(15);

/// A call whose answer takes some frames.
enum Pending {
    Picture(Call, Instant),
    /// A debugger command: how many console lines there were, and until when
    /// to wait for its end.
    Debug(Call, usize, Instant),
}

/// The server and its window.
#[derive(Default)]
pub struct Panel {
    pub open: bool,
    server: Option<(TcpServer, Receiver<Call>)>,
    pending: Option<Pending>,
    /// The port to use; empty: the system chooses.
    port: String,
    error: String,
}

impl Panel {
    /// Start the server on `port` (0: the system chooses); its connection
    /// file goes in `dir`. `wake` makes the window draw a frame.
    pub fn start(
        &mut self,
        port: u16,
        dir: &Path,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<u16, String> {
        self.stop();
        let (window, calls) = Window::new(wake);
        let server = TcpServer::start(window, dir, port)?;
        let port = server.port;
        self.server = Some((server, calls));
        Ok(port)
    }

    /// Start it for this window; returns the port.
    fn start_here(
        &mut self,
        port: u16,
        ctx: &egui::Context,
    ) -> Result<u16, String> {
        let ctx = ctx.clone();
        let wake = move || ctx.request_repaint_of(egui::ViewportId::ROOT);
        self.start(port, &rsvsim_mcp::info_dir()?, wake)
    }

    /// Stop it: the client is disconnected and the connection file deleted.
    pub fn stop(&mut self) {
        self.pending = None;
        self.server = None;
    }

    fn next(&self) -> Option<Call> {
        self.server.as_ref()?.1.try_recv().ok()
    }

    /// The MCP Server window.
    pub fn window(&mut self, ctx: &egui::Context) {
        let mut open = self.open;
        crate::window::host(
            ctx,
            "rsvsim-mcp",
            "MCP Server — rsvsim vision",
            [620.0, 400.0],
            &mut open,
            crate::window::DIALOG,
            |ui| self.contents(ui),
        );
        self.open = open;
    }

    fn contents(&mut self, ui: &mut egui::Ui) {
        let state = self
            .server
            .as_ref()
            .map(|(s, _)| (s.port, s.connected(), s.info.clone()));
        if let Some((port, connected, info)) = state {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Running").strong().color(p().head));
                ui.label(format!("on 127.0.0.1, port {port}"));
                if ui.button("Stop").clicked() {
                    self.stop();
                }
            });
            ui.label(if connected {
                "A client is connected."
            } else {
                "No client is connected."
            });
            ui.label(
                RichText::new(format!(
                    "Port and token are in {} (readable by you only).",
                    info.display()
                ))
                .color(p().dim),
            );
            // that changes without any input here
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        } else {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Stopped").strong());
                ui.add_space(8.0);
                ui.label("Port:");
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.port)
                        .hint_text("automatic")
                        .desired_width(70.0),
                );
                let enter = r.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.button("Start").clicked() || enter {
                    self.error = port_of(&self.port)
                        .and_then(|n| self.start_here(n, ui.ctx()))
                        .err()
                        .unwrap_or_default();
                }
            });
        }
        if !self.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.error);
        }
        ui.separator();
        ui.label(
            "While it runs, an MCP client on this computer (such as Claude \
             Code) can work in this window: open files, add signals, zoom, \
             measure, take pictures, and run rsvsim commands.",
        );
        ui.add_space(6.0);
        let exe = rsvsim_mcp::command::program()
            .map_or_else(|| "rsvsim".into(), |p| p.display().to_string());
        for (what, line) in [
            (
                "Connect Claude Code to this window (start the server first):",
                format!(
                    "claude mcp add rsvsim-window --scope user -- \"{exe}\" \
                     mcp --attach"
                ),
            ),
            (
                "Or only the rsvsim commands, without a window:",
                format!("claude mcp add rsvsim --scope user -- \"{exe}\" mcp"),
            ),
        ] {
            ui.label(what);
            ui.horizontal(|ui| {
                if ui.button("Copy").clicked() {
                    ui.ctx().copy_text(line.clone());
                }
                let line = RichText::new(line).monospace();
                ui.add(egui::Label::new(line).wrap());
            });
            ui.add_space(4.0);
        }
    }
}

fn port_of(text: &str) -> Result<u16, String> {
    match text.trim() {
        "" => Ok(0),
        t => t
            .parse()
            .map_err(|_| "the port is a number up to 65535, or empty".into()),
    }
}

/// `--mcp-serve`: start the server as the window opens.
pub fn serve(shell: &mut Shell, ctx: &egui::Context, port: u16) {
    match shell.mcp.start_here(port, ctx) {
        Ok(port) => shell.say(format!("MCP server on port {port}")),
        Err(e) => {
            shell.mcp.error = e;
            shell.mcp.open = true;
        }
    }
}

/// Before each frame: run the clients' waiting calls.
pub fn step(shell: &mut Shell, ctx: &egui::Context) {
    if let Some(p) = shell.mcp.pending.take() {
        shell.mcp.pending = wait(shell, ctx, p);
    }
    while shell.mcp.pending.is_none()
        && let Some(call) = shell.mcp.next()
    {
        if !call.take() {
            continue;
        }
        ctx.request_repaint();
        match call.name.as_str() {
            tools::WINDOW_IMAGE => {
                // reading back a window without a size ends the program
                let hidden = ctx.input(|i| {
                    let v = i.viewport();
                    v.minimized == Some(true)
                        || v.inner_rect.is_some_and(|r| {
                            r.width() < 1.0 || r.height() < 1.0
                        })
                });
                if hidden {
                    call.answer(Err("the window is minimized: ask the user \
                                     to restore it, or use export_waves"
                        .into()));
                    continue;
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                    egui::UserData::default(),
                ));
                shell.mcp.pending =
                    Some(Pending::Picture(call, Instant::now()));
            }
            "debug_command" => match debug(shell, &call.args) {
                Ok((logged, until)) => {
                    shell.mcp.pending =
                        Some(Pending::Debug(call, logged, until));
                }
                Err(e) => call.answer(Err(e)),
            },
            _ => {
                let r = tool(shell, ctx, &call.name, &call.args);
                call.answer(r);
            }
        }
    }
}

/// Answer a pending call, or keep it for the next frame.
fn wait(
    shell: &mut Shell,
    ctx: &egui::Context,
    pending: Pending,
) -> Option<Pending> {
    match pending {
        Pending::Picture(call, since) => {
            let img = ctx.input(|i| {
                i.raw.events.iter().find_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => {
                        Some(image.clone())
                    }
                    _ => None,
                })
            });
            if let Some(img) = img {
                call.answer(picture(&img));
                return None;
            }
            if since.elapsed() > PICTURE_TIME {
                call.answer(Err("no picture from the window system: other \
                                 windows may hide this one"
                    .into()));
                return None;
            }
            ctx.request_repaint();
            (!call.gone()).then_some(Pending::Picture(call, since))
        }
        Pending::Debug(call, before, until) => {
            if call.gone() {
                return None;
            }
            let Some(lv) = live(shell) else {
                call.answer(Err("the debugger is gone".into()));
                return None;
            };
            let late = Instant::now() >= until;
            if !lv.live.idle() && !late {
                ctx.request_repaint_after(Duration::from_millis(30));
                return Some(Pending::Debug(call, before, until));
            }
            let st = &lv.live.state;
            let new = (st.logged - before).min(st.console.len());
            let lines = &st.console[st.console.len() - new..];
            let failed = lines.iter().any(|l| l.0 == Line::Error);
            let mut out: Vec<&str> = lines
                .iter()
                .filter(|l| l.0 != Line::Cmd)
                .map(|l| l.1.as_str())
                .collect();
            let end = if late {
                "it still runs; vision_status tells when it stopped".into()
            } else {
                st.status()
            };
            out.push(&end);
            let out = out.join("\n");
            call.answer(if failed { Err(out) } else { text(out) });
            None
        }
    }
}

fn picture(img: &egui::ColorImage) -> ToolResult {
    let [w, h] = img.size;
    let f = w.div_ceil(PICTURE_WIDTH).max(1);
    let (ow, oh) = (w / f, h / f);
    let mut pixels = Vec::with_capacity(ow * oh);
    for y in 0..oh {
        for x in 0..ow {
            let mut sum = [0usize; 3];
            for k in 0..f * f {
                let c = img.pixels[(y * f + k / f) * w + x * f + k % f];
                for (s, v) in sum.iter_mut().zip([c.r(), c.g(), c.b()]) {
                    *s += usize::from(v);
                }
            }
            let [r, g, b] = sum.map(|s| (s / (f * f)) as u8);
            pixels.push(egui::Color32::from_rgb(r, g, b));
        }
    }
    let small = egui::ColorImage::new([ow, oh], pixels);
    Ok(vec![
        Content::Text(format!("the window, {ow}x{oh} pixels")),
        Content::Png(crate::app::png(&small)?),
    ])
}

fn live(shell: &mut Shell) -> Option<&mut crate::liveview::LiveView> {
    match shell.views.first_mut() {
        Some(View::Time(a)) => a.live.as_mut(),
        _ => None,
    }
}

/// Send a debugger command: how many console lines there were, and how long
/// to wait.
fn debug(shell: &mut Shell, a: &Args) -> Result<(usize, Instant), String> {
    let cmd = str_arg(a, "command").unwrap_or_default().trim().to_string();
    let Some(lv) = live(shell) else {
        return Err("this window does not debug: open one with \
                    `rsvsim debug --gui`"
            .into());
    };
    if cmd.is_empty() || cmd.contains(['\n', '\r']) {
        return Err("give one command".into());
    }
    if cmd.starts_with('!') {
        return Err("`!` runs shell commands: only the user can type those \
                    in the console"
            .into());
    }
    if !lv.live.idle() {
        return Err("the debugger is still busy with a command".into());
    }
    if !lv.live.state.running {
        return Err("the simulation has ended".into());
    }
    let secs = a.get("timeout_s").and_then(Value::as_u64).unwrap_or(60);
    let before = lv.live.state.logged;
    lv.live.send(&cmd);
    let until = Instant::now() + Duration::from_secs(secs.clamp(1, 3600));
    Ok((before, until))
}

/// A tool that answers at once.
pub fn tool(
    shell: &mut Shell,
    ctx: &egui::Context,
    name: &str,
    a: &Args,
) -> ToolResult {
    match name {
        "vision_status" => return text(format!("{:#}", status(shell))),
        "run_menu" => return menu(shell, ctx, str_arg(a, "entry")),
        "open_file" => {
            not_live(shell)?;
            let f = path(str_arg(a, "file").unwrap_or_default())?;
            shell.open_analysis(&f, str_arg(a, "analysis"))?;
            return text(format!(
                "opened {}\n{:#}",
                f.display(),
                status(shell)
            ));
        }
        "show_tab" => {
            not_live(shell)?;
            let n = a.get("tab").and_then(Value::as_u64).unwrap_or(0) as usize;
            if n == 0 || n > shell.nav.tabs.len() {
                return Err(format!(
                    "no tab {n}: there are {}",
                    shell.nav.tabs.len()
                ));
            }
            if bool_arg(a, "close") {
                shell.close(n - 1);
            } else {
                shell.show(n - 1);
            }
            return text(format!("{:#}", status(shell)));
        }
        _ => {}
    }
    let csv_unit = shell.csv_unit;
    let i = shell.nav.active;
    let r = match &mut shell.views[i] {
        View::Time(app) if app.no_file() => {
            Err("no file is open: open_file first".into())
        }
        View::Time(app) => time_tool(app, name, a, csv_unit),
        View::Sweep(app) => sweep_tool(app, name, a),
    }?;
    // the user sees what happens
    if !matches!(name, "list_signals" | "read_values") {
        let first = r.lines().next().unwrap_or_default();
        shell.say(format!("MCP: {first}"));
    }
    text(r)
}

fn not_live(shell: &Shell) -> Result<(), String> {
    if shell.live {
        return Err("the debugger's window has no tabs: use run_command \
                    with `vision FILE` for another window"
            .into());
    }
    Ok(())
}

/// A path as the client gives it, from the folder the window started in.
fn path(p: &str) -> Result<PathBuf, String> {
    if p.trim().is_empty() {
        return Err("give a file".into());
    }
    std::path::absolute(p).map_err(|e| format!("{p}: {e}"))
}

/// The window a call names, from 0.
fn which(a: &Args, count: usize) -> Result<Option<usize>, String> {
    let Some(n) = a.get("window").and_then(Value::as_u64) else {
        return Ok(None);
    };
    let i = usize::try_from(n).ok().and_then(|n| n.checked_sub(1));
    match i {
        Some(i) if i < count => Ok(Some(i)),
        _ => Err(format!(
            "no window {n}: there are {count} (run_menu \"View/New window\" \
             adds one)"
        )),
    }
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn some(v: Vec<String>, what: &str) -> Result<Vec<String>, String> {
    if v.is_empty() {
        return Err(format!("give {what}"));
    }
    Ok(v)
}

/// The names a client asked for, of `names`.
fn listed<'a>(names: impl Iterator<Item = &'a String>, a: &Args) -> String {
    let filter = str_arg(a, "filter").unwrap_or_default();
    let limit = a.get("limit").and_then(Value::as_u64).unwrap_or(200) as usize;
    let hits: Vec<&str> = names
        .map(String::as_str)
        .filter(|n| crate::model::contains_ci(n, filter))
        .collect();
    let mut s = hits[..hits.len().min(limit)].join("\n");
    if hits.is_empty() {
        s = "no signals".into();
    } else if hits.len() > limit {
        s.push_str(&format!("\n… and {} more", hits.len() - limit));
    }
    s
}

/// What `export_waves` asks for.
fn export(
    a: &Args,
    svg: &dyn Fn(&Opts) -> Result<String, String>,
    numbers: &dyn Fn(&Opts, data::Format) -> Result<String, String>,
) -> Result<String, String> {
    let to = path(str_arg(a, "file").unwrap_or_default())?;
    if to.exists() && !bool_arg(a, "overwrite") {
        return Err(format!(
            "{} exists: pass overwrite to replace it",
            to.display()
        ));
    }
    let width = a.get("width").and_then(Value::as_u64).unwrap_or(1200);
    let o = Opts {
        range: if bool_arg(a, "all") {
            Range::All
        } else {
            Range::View
        },
        width: width.clamp(200, 8000) as u32,
        title: str_arg(a, "title").unwrap_or_default().into(),
        cursors: true,
        high: str_arg(a, "high").unwrap_or("1").into(),
    };
    let ext = to.extension().map(|e| e.to_string_lossy().into_owned());
    if let Some(f) = ext.and_then(|e| data::Format::of(&e)) {
        std::fs::write(&to, numbers(&o, f)?)
            .map_err(|e| format!("can't write {}: {e}", to.display()))?;
        return Ok(format!("wrote {}", to.display()));
    }
    crate::app::write_export(&svg(&o)?, &to, Default::default())?;
    Ok(format!("wrote {}", to.display()))
}

/// `none`, or a value `read` understands.
fn cursor<T>(
    text: &str,
    read: impl Fn(&str) -> Result<T, String>,
) -> Result<Option<T>, String> {
    if text.trim().eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    read(text).map(Some)
}

// ---- time plots ----

fn time_tool(
    app: &mut App,
    name: &str,
    a: &Args,
    csv_unit: Zs,
) -> Result<String, String> {
    if let Some(w) = which(a, app.m.windows)? {
        app.m.active = w;
    }
    let m = &mut app.m;
    m.use_window(m.active);
    let (unit, end) = (m.source.unit(csv_unit), m.end);
    let time = |t: &str| -> Result<Zs, String> {
        let t = parse_time(t.trim(), unit)?;
        if t > end {
            return Err(format!(
                "{} is after the end, {}",
                format_time(t),
                format_time(end)
            ));
        }
        Ok(t)
    };
    Ok(match name {
        "list_signals" => listed(m.names.iter(), a),
        "add_signals" => {
            let specs = some(list_arg(a, "signals"), "signals")?;
            let mut n = 0;
            for (s, style) in resolve_specs(&m.names, &specs)? {
                n += m.add_styled(&[s], None, style_name(style));
            }
            format!(
                "added {}; the window has {}",
                count(n, "signal"),
                shown(m).len()
            )
        }
        "remove_signals" => {
            let all = bool_arg(a, "all");
            let mut gone = list_arg(a, "signals");
            if !all {
                gone = some(gone, "signals, or all")?;
                let names = shown(m)
                    .iter()
                    .map(|i| m.lanes[*i].name.clone())
                    .collect::<Vec<_>>();
                gone = gone
                    .iter()
                    .map(|s| {
                        rsvsim_wave::resolve_name(
                            names.iter().map(String::as_str),
                            s,
                        )
                    })
                    .collect::<Result<_, _>>()?;
            }
            let lanes = shown(m);
            let mut n = 0;
            for i in lanes.into_iter().rev() {
                if all || gone.contains(&m.lanes[i].name) {
                    m.remove(i);
                    n += 1;
                }
            }
            format!("removed {}", count(n, "signal"))
        }
        "zoom" => {
            let from = str_arg(a, "from").map(time).transpose()?;
            let to = str_arg(a, "to").map(time).transpose()?;
            if from.is_none() && to.is_none() {
                m.view = m.fit();
            } else {
                let (from, to) = (from.unwrap_or(0), to.unwrap_or(end));
                if from >= to {
                    return Err("from must be before to".into());
                }
                m.view.show(from as f64, to as f64, end);
            }
            let (from, to) = range(m.view);
            format!("shows {from} to {to}")
        }
        "set_cursors" => {
            // both are read before one is set
            let ca = str_arg(a, "a").map(|t| cursor(t, time)).transpose()?;
            let cb = str_arg(a, "b").map(|t| cursor(t, time)).transpose()?;
            m.cursor_a = ca.unwrap_or(m.cursor_a);
            m.cursor_b = cb.unwrap_or(m.cursor_b);
            let w = m.active;
            let place = |t: Option<Zs>| t.map_or("off".into(), format_time);
            format!(
                "cursor A {}, B {}\n{:#}",
                place(m.cursor_a),
                place(m.cursor_b),
                time_window(m, w)
            )
        }
        "read_values" => {
            let t = time(str_arg(a, "at").unwrap_or_default())?;
            let specs = list_arg(a, "signals");
            let mut out = Vec::new();
            if specs.is_empty() {
                for i in shown(m) {
                    let name = m.lanes[i].name.clone();
                    out.push(format!("{name} = {}", m.value_text(i, t)));
                }
            } else {
                for (name, style) in resolve_specs(&m.expr_names(), &specs)? {
                    let one = std::slice::from_ref(&name);
                    let v = m.with_loaded(one, |m| {
                        let sig = m.sigs.get(&name)?;
                        let unit = m.unit(&name);
                        Some(lane_value(sig, t, plain(sig, style), unit))
                    });
                    let v = v.ok_or_else(|| format!("can't read {name}"))?;
                    out.push(format!("{name} = {v}"));
                }
            }
            if out.is_empty() {
                return Err("no signals are shown: name some".into());
            }
            format!("at {}\n{}", format_time(t), out.join("\n"))
        }
        "calculate" => {
            let f = str_arg(a, "formula").unwrap_or_default().trim();
            if f.is_empty() {
                return Err("give a formula".into());
            }
            let between = bool_arg(a, "between_cursors");
            if between && (m.cursor_a.is_none() || m.cursor_b.is_none()) {
                return Err("set both cursors first (set_cursors)".into());
            }
            let as_name = str_arg(a, "plot_as").map(str::trim);
            if as_name == Some("") {
                return Err("plot_as: give a name".into());
            }
            // the user's own choice in the panel stays
            let was = std::mem::replace(&mut app.calc.between, between);
            app.calc.text = f.into();
            match as_name {
                Some(n) => app.calc.plot(m, n, f),
                None => app.calc.run(m, f),
            }
            app.calc.between = was;
            let r = app.calc.answer()?;
            if as_name.is_none() && r.contains("press Plot") {
                "the result is a signal: pass plot_as to draw it".into()
            } else {
                r
            }
        }
        "spectrum" => {
            let text = |k: &str| str_arg(a, k).unwrap_or_default().to_string();
            let signal = m.full_name(&text("signal"))?;
            let clock = match text("clock").as_str() {
                "" => String::new(),
                c => m.full_name(c)?,
            };
            let between = bool_arg(a, "between_cursors");
            if between && (m.cursor_a.is_none() || m.cursor_b.is_none()) {
                return Err("set both cursors first (set_cursors)".into());
            }
            let s = &mut app.spectrum;
            s.open(&signal);
            (s.freq, s.window) = (text("freq"), text("window"));
            (s.band, s.clock) = (text("band"), clock);
            s.range = if between {
                crate::spectrum::Range::Cursors
            } else {
                crate::spectrum::Range::All
            };
            s.text(&mut app.m)?
        }
        "eye" => {
            let text = |k: &str| str_arg(a, k).unwrap_or_default().to_string();
            let signal = m.full_name(&text("signal"))?;
            let clock = match text("clock").as_str() {
                "" => String::new(),
                c => m.full_name(c)?,
            };
            let between = bool_arg(a, "between_cursors");
            if between && (m.cursor_a.is_none() || m.cursor_b.is_none()) {
                return Err("set both cursors first (set_cursors)".into());
            }
            let e = &mut app.eye;
            e.open(&signal);
            (e.rate, e.level, e.clock) = (text("rate"), text("level"), clock);
            e.range = if between {
                crate::spectrum::Range::Cursors
            } else {
                crate::spectrum::Range::All
            };
            e.text(&mut app.m)?
        }
        "define_function" => define(a)?,
        "xy_plot" => {
            let x = m.full_name(str_arg(a, "x").unwrap_or_default())?;
            let y = list_arg(a, "y")
                .iter()
                .map(|n| m.full_name(n))
                .collect::<Result<Vec<_>, _>>()?;
            let between = bool_arg(a, "between_cursors");
            if between && (m.cursor_a.is_none() || m.cursor_b.is_none()) {
                return Err("set both cursors first (set_cursors)".into());
            }
            app.versus.open(&x, &y);
            app.versus.range = if between {
                crate::spectrum::Range::Cursors
            } else {
                crate::spectrum::Range::All
            };
            app.versus.text(&mut app.m)?
        }
        "compare_file" => {
            if app.live.is_some() {
                return Err("not while debugging".into());
            }
            let f = path(str_arg(a, "file").unwrap_or_default())?;
            let tol = ["tolerance", "time_tolerance"]
                .map(|k| str_arg(a, k).unwrap_or_default().to_string());
            if tol.iter().any(|t| !t.is_empty()) {
                app.set_tolerance(&tol[0], &tol[1])?;
            }
            app.compare_with(&f);
            let m = &app.m;
            let Some(c) = m.compare.as_ref().filter(|c| c.path == f) else {
                return Err(app.status().to_string());
            };
            let first = c.diffs.values().flatten().map(|d| d.0).min();
            let mut s = format!(
                "comparing with {}: {} in the shown signals",
                f.display(),
                count(m.difference_count(), "difference")
            );
            if let Some(t) = first {
                s.push_str(&format!(", the first at {}", format_time(t)));
            }
            for (name, t, by) in m.worst() {
                s.push_str(&format!(
                    "\n{name}: at most {} off, at {}",
                    si6(by.abs(), m.unit(name)),
                    si6(rsvsim_wave::measure::seconds(t), "s")
                ));
            }
            if !c.missing.is_empty() {
                s.push_str(&format!(
                    "\nnot in that file: {}",
                    c.missing.join(", ")
                ));
            }
            s
        }
        "export_waves" => {
            export(a, &|o| crate::app::export_svg(m, o), &|o, f| {
                crate::app::export_data(m, o, f)
            })?
        }
        _ => return Err(format!("unknown tool `{name}`")),
    })
}

/// The lanes of the framed window.
fn shown(m: &Model) -> Vec<usize> {
    (0..m.lanes.len())
        .filter(|i| m.lanes[*i].window == m.active)
        .collect()
}

/// Numbers with a point as analog values, others in hex.
fn plain(sig: &Sig, style: Style) -> Style {
    let real =
        sig.linear || matches!(sig.changes.first(), Some((_, Val::Real(_))));
    match style {
        Style::Auto if real => Style::Analog,
        Style::Auto => Style::Hex,
        s => s,
    }
}

fn range(v: Zoom) -> (String, String) {
    // rounded: a zoomed view ends anywhere
    let t = |t: f64| si6(t.max(0.0) * 1e-21, "s");
    (t(v.from), t(v.to))
}

fn time_window(m: &mut Model, w: usize) -> Value {
    m.use_window(w);
    let (from, to) = range(m.view);
    let signals: Vec<Value> = (0..m.lanes.len())
        .filter(|i| m.lanes[*i].window == w)
        .map(|i| {
            let l = &m.lanes[i];
            let mut v = json!({
                "name": l.name, "style": style_name(m.style(i)),
            });
            if let Some(e) = &l.expr {
                v["formula"] = json!(e);
            }
            for (k, t) in [("at_a", m.cursor_a), ("at_b", m.cursor_b)] {
                if let Some(t) = t {
                    v[k] = json!(m.value_text(i, t));
                }
            }
            v
        })
        .collect();
    json!({
        "window": w + 1,
        "framed": w == m.active,
        "from": from,
        "to": to,
        "cursor_a": m.cursor_a.map(format_time),
        "cursor_b": m.cursor_b.map(format_time),
        "signals": signals,
    })
}

// ---- DC and AC plots ----

fn sweep_tool(app: &mut XyApp, name: &str, a: &Args) -> Result<String, String> {
    if let Some(w) = which(a, app.windows)? {
        app.active = w;
    }
    app.use_window(app.active);
    let unit = app.plot.x_unit.clone();
    let (lo, hi) = app.plot.x_range();
    let x = |t: &str| -> Result<f64, String> {
        let v = parse_si(t)?;
        // sweeps stop a rounding error before their end
        let tol = 1e-9 * lo.abs().max(hi.abs());
        if v < lo - tol || v > hi + tol {
            return Err(format!(
                "{t} is outside the sweep, {} to {}",
                si6(lo, &unit),
                si6(hi, &unit)
            ));
        }
        Ok(v)
    };
    Ok(match name {
        "list_signals" => listed(app.plot.names().iter(), a),
        "add_signals" => {
            let specs = some(list_arg(a, "signals"), "signals")?;
            for s in &specs {
                app.plot.series(s)?;
            }
            let n = specs.len();
            specs.into_iter().for_each(|s| app.add(s));
            format!("added {}", count(n, "signal"))
        }
        "remove_signals" => {
            let mut gone = list_arg(a, "signals");
            let all = bool_arg(a, "all");
            if !all {
                gone = some(gone, "signals, or all")?;
            }
            let n = app.remove(&|s| {
                all || gone.iter().any(|g| g.eq_ignore_ascii_case(s))
            });
            if n == 0 && !all {
                return Err("the window does not show that: use the names \
                            in vision_status"
                    .into());
            }
            format!("removed {}", count(n, "signal"))
        }
        "zoom" => {
            let from = str_arg(a, "from").map(x).transpose()?;
            let to = str_arg(a, "to").map(x).transpose()?;
            if from.is_none() && to.is_none() {
                app.fit();
            } else {
                let (from, to) = (from.unwrap_or(lo), to.unwrap_or(hi));
                if from >= to {
                    return Err("from must be below to".into());
                }
                app.show(from, to);
            }
            let (from, to) = app.range();
            format!("shows {} to {}", si6(from, &unit), si6(to, &unit))
        }
        "set_cursors" => {
            let ca = str_arg(a, "a").map(|t| cursor(t, x)).transpose()?;
            let cb = str_arg(a, "b").map(|t| cursor(t, x)).transpose()?;
            app.cursor_a = ca.unwrap_or(app.cursor_a);
            app.cursor_b = cb.unwrap_or(app.cursor_b);
            let w = app.active;
            let place =
                |x: Option<f64>| x.map_or("off".into(), |x| si6(x, &unit));
            format!(
                "cursor A {}, B {}\n{:#}",
                place(app.cursor_a),
                place(app.cursor_b),
                sweep_window(app, w)
            )
        }
        "read_values" => {
            let at = x(str_arg(a, "at").unwrap_or_default())?;
            let specs = list_arg(a, "signals");
            let series = if specs.is_empty() {
                app.panels
                    .iter()
                    .filter(|p| p.window == app.active)
                    .flat_map(|p| p.parts.iter().map(|s| s.1.clone()))
                    .collect()
            } else {
                specs
                    .iter()
                    .map(|s| app.plot.series(s))
                    .collect::<Result<Vec<_>, _>>()?
            };
            if series.is_empty() {
                return Err("no signals are shown: name some".into());
            }
            let lines: Vec<String> = series
                .iter()
                .map(|s| format!("{} = {}", s.name, at_x(s, at, app.log)))
                .collect();
            format!("at {}\n{}", si6(at, &unit), lines.join("\n"))
        }
        "export_waves" => {
            export(a, &|o| app.export(o), &|o, f| app.export_data(o, f))?
        }
        "calculate" => {
            let f = str_arg(a, "formula").unwrap_or_default().trim();
            if f.is_empty() {
                return Err("give a formula".into());
            }
            if str_arg(a, "plot_as").is_some() {
                app.plot.series(f)?;
                app.add(f.to_string());
                return Ok(format!("added {f}"));
            }
            let e = rsvsim_wave::sweep::evaluate(
                &app.plot,
                f,
                &Default::default(),
            )?;
            if crate::sweepcalc::is_curve(&e) {
                return Err("the result is a curve: give plot_as to draw it, \
                            or measure it, e.g. ymax(...)"
                    .into());
            }
            app.calc.run(&app.plot, f);
            format!("{f} = {}", crate::sweepcalc::lines(&e).join(", "))
        }
        "define_function" => define(a)?,
        "spectrum" | "eye" | "xy_plot" | "compare_file" => {
            return Err("only for time plots (transient analyses)".into());
        }
        _ => return Err(format!("unknown tool `{name}`")),
    })
}

/// A function for the formulas, until the window closes.
fn define(a: &Args) -> Result<String, String> {
    let text = str_arg(a, "definition").unwrap_or_default();
    let f = rsvsim_wave::func::parse(text)
        .unwrap_or_else(|| Err("write name(a, b) = formula".into()))?;
    let shown = format!("formulas know {f}");
    rsvsim_wave::func::define(f);
    Ok(shown)
}

/// The value of each curve at `x`.
fn at_x(s: &rsvsim_wave::xy::Series, x: f64, log: bool) -> String {
    s.curves
        .iter()
        .map(|c| {
            let v = value_at(c, x, log)
                .map_or("none".into(), |v| value_text(v, &s.unit));
            match &c.label {
                Some(l) => format!("{l}: {v}"),
                None => v,
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn sweep_window(app: &mut XyApp, w: usize) -> Value {
    app.use_window(w);
    let unit = &app.plot.x_unit;
    let (from, to) = app.range();
    let signals: Vec<Value> = app
        .panels
        .iter()
        .filter(|p| p.window == w)
        .flat_map(|p| &p.parts)
        .map(|(spec, s)| {
            let mut v = json!({ "name": spec, "unit": s.unit });
            for (k, x) in [("at_a", app.cursor_a), ("at_b", app.cursor_b)] {
                if let Some(x) = x {
                    v[k] = json!(at_x(s, x, app.log));
                }
            }
            v
        })
        .collect();
    json!({
        "window": w + 1,
        "framed": w == app.active,
        "from": si6(from, unit),
        "to": si6(to, unit),
        "log_x": app.log,
        "cursor_a": app.cursor_a.map(|x| si6(x, unit)),
        "cursor_b": app.cursor_b.map(|x| si6(x, unit)),
        "signals": signals,
    })
}

// ---- the whole window ----

fn status(shell: &mut Shell) -> Value {
    let i = shell.nav.active;
    let tabs: Vec<Value> = shell
        .nav
        .tabs
        .iter()
        .enumerate()
        .map(|(k, (d, title))| {
            json!({
                "tab": k + 1, "title": title, "file": d.file, "front": k == i,
            })
        })
        .collect();
    let files: Vec<&PathBuf> =
        shell.nav.files.iter().map(|e| &e.file).collect();
    let mut out = json!({ "files": files, "tabs": tabs });
    match &mut shell.views[i] {
        View::Time(app) if app.no_file() => {
            out["front"] = json!("no file is open");
        }
        View::Time(app) => {
            let m = &mut app.m;
            let windows: Vec<Value> =
                (0..m.windows).map(|w| time_window(m, w)).collect();
            m.use_window(m.active);
            out["front"] = json!({
                "kind": "time",
                "end": format_time(m.end),
                "signals_in_file": m.names.len(),
                "windows": windows,
            });
            if let Some(c) = &m.compare {
                out["front"]["compared_with"] = json!(c.path);
                out["front"]["differences"] = json!(m.difference_count());
            }
            if let Some(lv) = &app.live {
                let st = &lv.live.state;
                out["debugger"] = json!({
                    "top": st.top,
                    "state": st.status(),
                    "busy": !lv.live.idle(),
                    "ended": !st.running,
                    "points": st.points.iter()
                        .map(|p| format!("{} {} {}", p.id, p.kind, p.text))
                        .collect::<Vec<_>>(),
                });
            }
        }
        View::Sweep(app) => {
            let windows: Vec<Value> =
                (0..app.windows).map(|w| sweep_window(app, w)).collect();
            app.use_window(app.active);
            let (lo, hi) = app.plot.x_range();
            out["front"] = json!({
                "kind": app.plot.analysis,
                "x": app.plot.x_name,
                "sweep": [si6(lo, &app.plot.x_unit), si6(hi, &app.plot.x_unit)],
                "signals_in_file": app.plot.names().len(),
                "windows": windows,
            });
        }
    }
    out
}

/// What a client uses instead of an entry that opens a file dialog, or that
/// is the user's.
fn instead(c: Cmd) -> Option<&'static str> {
    Some(match c {
        Cmd::Open | Cmd::AddFiles => "it asks the user: use open_file",
        Cmd::Compare => "it asks the user: use compare_file",
        Cmd::LoadLog => {
            "it asks the user for a file: `rsvsim vision FILE --log LOG` \
             (run_command) opens a window with one"
        }
        Cmd::Screenshot => "it asks the user: use window_image",
        Cmd::Export => "it asks the user: use export_waves",
        Cmd::Quit | Cmd::Mcp => "only the user can choose it",
        _ => return None,
    })
}

fn menu(
    shell: &mut Shell,
    ctx: &egui::Context,
    entry: Option<&str>,
) -> ToolResult {
    let kind = if shell.live { Kind::Live } else { Kind::Waves };
    let page = shell.front();
    let mut list = Vec::new();
    for (menu, entries) in plan(kind) {
        for e in entries {
            let Entry::Item {
                cmd, label, check, ..
            } = e
            else {
                continue;
            };
            let name = format!("{menu}/{label}");
            let (can, on) = page.menu_state(cmd);
            let Some(want) = entry else {
                if instead(cmd).is_none() {
                    list.push(format!(
                        "{name}{}{}",
                        if check && on { "  [on]" } else { "" },
                        if can { "" } else { "  [not now]" },
                    ));
                }
                continue;
            };
            let bare = |s: &str| {
                s.replace('…', "").replace("...", "").trim().to_lowercase()
            };
            if bare(want) != bare(&name) {
                continue;
            }
            if let Some(why) = instead(cmd) {
                return Err(format!("{name}: {why}"));
            }
            if !can {
                return Err(format!("{name} can't be chosen now"));
            }
            page.menu(cmd, ctx);
            let on = page.menu_state(cmd).1;
            page.say(format!("MCP: {name}"));
            return text(match (check, on) {
                (true, true) => format!("{name}: on"),
                (true, false) => format!("{name}: off"),
                _ => format!("chose {name}"),
            });
        }
    }
    match entry {
        None => text(list.join("\n")),
        Some(e) => Err(format!(
            "no menu entry `{e}`: run_menu without entry lists them"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Start;
    use rsvsim_wave::Source;

    fn raw(name: &str, x: &str, points: &str, n: usize) -> String {
        format!(
            "Title: t\nPlotname: {name}\nFlags: real\nNo. Variables: 3\n\
             No. Points: {n}\nVariables:\n\t0\t{x}\t{x}\n\
             \t1\tv(in)\tvoltage\n\t2\tv(out)\tvoltage\nValues:\n{points}"
        )
    }

    /// A folder with `t.raw`: a transient analysis of 1 us and a DC sweep.
    fn file() -> (tempfile::TempDir, String) {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("t.raw");
        let tran = "0\t0\n\t0\n\t4\n1\t5e-7\n\t1\n\t2\n2\t1e-6\n\t2\n\t0\n";
        let dc = "0\t1\n\t1\n\t0\n1\t2\n\t2\n\t3\n";
        let text = raw("Transient Analysis", "time", tran, 3)
            + &raw("DC transfer characteristic", "v-sweep", dc, 2);
        std::fs::write(&f, text).unwrap();
        let f = f.display().to_string();
        (d, f)
    }

    fn shell() -> Shell {
        let none = Model::new(Source::Samples {
            path: PathBuf::new(),
            sigs: Vec::new(),
            about: None,
        });
        let app = App::new(none, Start::plain(String::new()));
        Shell::new(View::Time(Box::new(app)), None, 1)
    }

    fn run(s: &mut Shell, name: &str, a: Value) -> Result<String, String> {
        let ctx = egui::Context::default();
        let a = a.as_object().unwrap();
        // what a client may send
        let defs = tools::window_defs();
        defs.iter().find(|d| d.name == name).unwrap().check(a)?;
        tool(s, &ctx, name, a).map(|c| match c.first() {
            Some(Content::Text(t)) => t.clone(),
            _ => String::new(),
        })
    }

    fn front(s: &mut Shell) -> Value {
        status(s)["front"].take()
    }

    #[test]
    fn a_client_works_on_a_time_plot() {
        let (d, f) = file();
        let mut s = shell();
        let e = run(&mut s, "zoom", json!({})).unwrap_err();
        assert!(e.contains("open_file"), "{e}");
        run(&mut s, "open_file", json!({ "file": f })).unwrap();
        assert_eq!(front(&mut s)["kind"], "time");
        let names = |s: &mut Shell| {
            front(s)["windows"][0]["signals"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v["name"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        assert!(names(&mut s).is_empty(), "a file opens empty");
        run(
            &mut s,
            "add_signals",
            json!({ "signals": ["v(in)", "v(out)"] }),
        )
        .unwrap();
        assert_eq!(names(&mut s), ["v(in)", "v(out)"]);
        run(&mut s, "remove_signals", json!({ "signals": ["v(in)"] })).unwrap();
        assert_eq!(names(&mut s), ["v(out)"]);

        let t = run(&mut s, "read_values", json!({ "at": "250ns" })).unwrap();
        assert!(t.contains("v(out) = 3 V"), "{t}");
        let t = json!({ "at": "250ns", "signals": ["v(in)"] });
        let t = run(&mut s, "read_values", t).unwrap();
        assert!(t.contains("v(in) = 500 mV"), "{t}");
        let e = run(&mut s, "read_values", json!({ "at": "2us" })).unwrap_err();
        assert!(e.contains("after the end"), "{e}");

        let t = run(&mut s, "zoom", json!({ "from": "200ns", "to": "400ns" }));
        assert_eq!(t.unwrap(), "shows 200 ns to 400 ns");
        let c = json!({ "a": "0", "b": "500ns" });
        let t = run(&mut s, "set_cursors", c).unwrap();
        assert!(t.contains("\"at_a\": \"4 V\""), "{t}");
        let c = json!({ "formula": "ymax(v(out))-1" });
        let t = run(&mut s, "calculate", c).unwrap();
        assert!(t.contains("= 3"), "{t}");
        let c = json!({ "formula": "v(in)+v(out)", "plot_as": "sum" });
        run(&mut s, "calculate", c).unwrap();
        assert_eq!(names(&mut s), ["v(out)", "sum"]);
        let c = json!({ "formula": "nothing(1)" });
        assert!(run(&mut s, "calculate", c).is_err());

        // a window of its own zoom
        let m = json!({ "entry": "view/new window" });
        run(&mut s, "run_menu", m).unwrap();
        let a = json!({ "signals": ["v(in)"], "window": 2 });
        run(&mut s, "add_signals", a).unwrap();
        let w = &front(&mut s)["windows"];
        assert_eq!(w[1]["signals"][0]["name"], "v(in)");
        assert_eq!(
            (&w[0]["from"], &w[1]["from"]),
            (&json!("200 ns"), &json!("0 s"))
        );
        let a = json!({ "signals": ["v(in)"], "window": 3 });
        assert!(run(&mut s, "add_signals", a).is_err());

        let out = d.path().join("o.svg").display().to_string();
        run(&mut s, "export_waves", json!({ "file": out })).unwrap();
        let e = run(&mut s, "export_waves", json!({ "file": out }));
        assert!(e.unwrap_err().contains("overwrite"));
        let out = d.path().join("out.csv");
        run(&mut s, "export_waves", json!({ "file": out })).unwrap();
        let t = std::fs::read_to_string(&out).unwrap();
        assert!(t.starts_with("time_s,"), "{t}");
        let c =
            json!({ "file": f, "tolerance": "1%", "time_tolerance": "1ns" });
        let t = run(&mut s, "compare_file", c).unwrap();
        assert!(t.contains("0 differences"), "{t}");
        // this file is far too short for a reading, but the panel opens
        let r = run(&mut s, "spectrum", json!({ "signal": "v(out)" }));
        assert!(!r.is_ok_and(|t| t.is_empty()));
        let c = json!({ "signal": "nothing" });
        assert!(run(&mut s, "spectrum", c).is_err());
        let c = json!({ "signal": "nothing" });
        assert!(run(&mut s, "eye", c).is_err());
        let c = json!({ "x": "v(out)", "y": ["v(out)"] });
        assert!(run(&mut s, "xy_plot", c).unwrap().contains("points"));
        let c = json!({ "x": "v(out)", "y": [] });
        assert!(run(&mut s, "xy_plot", c).is_err());
        let c = json!({ "definition": "mcp_twice(x) = 2*x" });
        run(&mut s, "define_function", c).unwrap();
        let c = json!({ "formula": "mcp_twice(4)" });
        assert!(run(&mut s, "calculate", c).unwrap().contains("= 8"));
        let c = json!({ "definition": "avg(x) = 2*x" });
        assert!(run(&mut s, "define_function", c).is_err());
        let c = json!({ "signal": "v(out)", "rate": "x" });
        assert!(run(&mut s, "eye", c).is_err());
        let c = json!({ "file": f, "tolerance": "much" });
        assert!(run(&mut s, "compare_file", c).is_err());
    }

    #[test]
    fn a_client_works_on_a_sweep() {
        let (_d, f) = file();
        let mut s = shell();
        run(&mut s, "open_file", json!({ "file": f })).unwrap();
        let a = json!({ "file": f, "analysis": "dc" });
        run(&mut s, "open_file", a).unwrap();
        assert_eq!(s.nav.tabs.len(), 2);
        run(&mut s, "remove_signals", json!({ "all": true })).unwrap();
        run(&mut s, "add_signals", json!({ "signals": ["out"] })).unwrap();
        let t = run(&mut s, "set_cursors", json!({ "a": "1.5" })).unwrap();
        assert!(t.contains("\"at_a\": \"1.5 V\""), "{t}");
        assert!(run(&mut s, "zoom", json!({ "from": "3" })).is_err());
        assert!(
            run(&mut s, "add_signals", json!({ "signals": ["no"] })).is_err()
        );
        let c = json!({ "formula": "cross(v(out), 1)" });
        let t = run(&mut s, "calculate", c).unwrap();
        assert!(t.starts_with("cross(v(out), 1) = "), "{t}");
        let c = |f: &str| json!({ "formula": f });
        assert!(run(&mut s, "calculate", c("v(out)*2")).is_err());
        assert!(run(&mut s, "calculate", c("bw(v(out))")).is_err());
        let c = json!({ "formula": "v(out)*2", "plot_as": "twice" });
        run(&mut s, "calculate", c).unwrap();
        run(&mut s, "show_tab", json!({ "tab": 2, "close": true })).unwrap();
        assert_eq!(front(&mut s)["kind"], "time");
        assert!(run(&mut s, "show_tab", json!({ "tab": 2 })).is_err());
    }

    #[test]
    fn menu_entries_that_ask_the_user_are_refused() {
        let mut s = shell();
        let list = run(&mut s, "run_menu", json!({})).unwrap();
        assert!(list.contains("View/Fit horizontal"), "{list}");
        assert!(!list.contains("Open"), "{list}");
        for (e, says) in [
            ("File/Open…", "open_file"),
            ("File/MCP Server", "only the user"),
            ("File/Save session", "can't be chosen now"),
            ("View/Nothing", "no menu entry"),
        ] {
            let r = run(&mut s, "run_menu", json!({ "entry": e }));
            assert!(r.unwrap_err().contains(says), "{e}");
        }
    }

    #[test]
    fn a_picture_keeps_its_colours() {
        let c = egui::Color32::from_rgb(10, 200, 30);
        let img = egui::ColorImage::filled([2 * PICTURE_WIDTH, 4], c);
        let r = picture(&img).unwrap();
        let Content::Text(t) = &r[0] else { panic!() };
        assert!(t.contains("2400x2"), "{t}");
        assert!(matches!(&r[1], Content::Png(b) if b.starts_with(b"\x89PNG")));
    }
}
