//! The macOS menu bar: the same menus as the window's egui menu bar, shown
//! at the top of the screen as macOS applications do. Linux and Windows keep
//! the egui menu bar inside the window.
//!
//! The plan (labels, check items, keys) is plain data built on every
//! platform, so it is tested without a running `NSApplication`; only
//! [`macos`] calls `muda`. A native item sends a [`Cmd`] that the window runs
//! exactly as a click on the egui entry does.
//!
//! Keys: every entry's key is a native accelerator, so macOS shows it at the
//! right of the menu: ⌘O, ⌘S, ⌘Q, ⌘, ; F5/F10/⇧F10 for the debugger; and the
//! window's single keys (+, −, F, Z). The single keys are switched off while
//! a text field (search, console, Settings) has the keyboard, so typing
//! there isn't taken by the menu. ⌘A/C/V/X/Z are left to the text fields, ⌘H
//! to Hide.
//!
//! After Rxcircuit's `crates/rxc-ui/src/native_menu.rs` (MIT licence,
//! Copyright (c) the Rxcircuit authors), much reduced.

/// What a menu entry does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cmd {
    Open,
    AddFiles,
    CloseTab,
    Compare,
    LoadLog,
    SaveSession,
    LoadSession,
    Screenshot,
    Export,
    Mcp,
    Quit,
    ZoomIn,
    ZoomOut,
    Fit,
    FitVertical,
    ZoomCursors,
    ZoomBack,
    LogX,
    PlotsAuto,
    PlotsAnalog,
    PlotsDigital,
    Merge,
    Split,
    NewWindow,
    CloseWindow,
    Analysis,
    AnalysisPopped,
    Calculator,
    CalculatorPopped,
    Spectrum,
    SpectrumPopped,
    Eye,
    EyePopped,
    Versus,
    VersusPopped,
    BLanes,
    Step,
    StepN,
    Continue,
    Back,
    Follow,
    TabConsole,
    TabPoints,
    TabSource,
    DebugPopped,
    DeleteAll,
    Help,
    About,
    Settings,
}

/// A native accelerator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// ⌘ + letter.
    Cmd(char),
    /// A function key (1..=12), with or without ⇧.
    F(u8, bool),
    /// A single character key without modifiers (+, -, f, z), off while
    /// typing.
    Char(char),
}

/// An entry of a menu.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    Item {
        cmd: Cmd,
        label: String,
        /// Shows an on/off state.
        check: bool,
        key: Option<Key>,
    },
    Sep,
}

/// A menu of the menu bar: its title and entries.
pub type Menu = (&'static str, Vec<Entry>);

fn item(cmd: Cmd, label: &str, key: Option<Key>) -> Entry {
    Entry::Item {
        cmd,
        label: label.into(),
        check: false,
        key,
    }
}

fn check(cmd: Cmd, label: &str) -> Entry {
    Entry::Item {
        cmd,
        label: label.into(),
        check: true,
        key: None,
    }
}

/// Which window the menus are for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Files in tabs: the time view and the DC/AC view (what a view does
    /// not have is disabled; the menu bar can't be installed twice).
    Waves,
    /// The time view while debugging (`rsvsim debug --gui`).
    Live,
}

/// The menus of a window, as in its egui menu bar (the application menu
/// with About/Hide/Quit is added by [`macos`]).
pub fn plan(kind: Kind) -> Vec<Menu> {
    let live = kind == Kind::Live;
    let mut file = Vec::new();
    if !live {
        file.push(item(Cmd::Open, "Open…", Some(Key::Cmd('o'))));
    }
    if !live {
        file.push(item(Cmd::AddFiles, "Add files to the list…", None));
        file.push(item(Cmd::CloseTab, "Close tab", Some(Key::Cmd('w'))));
        file.push(Entry::Sep);
    }
    file.push(item(Cmd::Compare, "Compare with…", None));
    file.push(item(Cmd::LoadLog, "Load log…", None));
    if kind == Kind::Waves {
        file.push(Entry::Sep);
        file.push(item(Cmd::SaveSession, "Save session", Some(Key::Cmd('s'))));
        file.push(item(Cmd::LoadSession, "Load session", None));
    }
    file.push(Entry::Sep);
    file.push(item(Cmd::Screenshot, "Save screenshot…", None));
    file.push(item(Cmd::Export, "Export waves…", None));
    file.push(Entry::Sep);
    file.push(item(Cmd::Mcp, "MCP Server…", None));

    let mut view = vec![
        item(Cmd::ZoomIn, "Zoom in", Some(Key::Char('+'))),
        item(Cmd::ZoomOut, "Zoom out", Some(Key::Char('-'))),
        item(Cmd::Fit, "Fit horizontal", Some(Key::Char('f'))),
        item(Cmd::FitVertical, "Fit vertical", None),
        item(Cmd::ZoomBack, "Zoom back", Some(Key::Char('b'))),
    ];
    view.push(item(
        Cmd::ZoomCursors,
        "Zoom to cursors",
        Some(Key::Char('z')),
    ));
    view.push(Entry::Sep);
    view.push(check(Cmd::PlotsAuto, "Plots: auto"));
    view.push(check(Cmd::PlotsAnalog, "Plots: analog"));
    view.push(check(Cmd::PlotsDigital, "Plots: digital"));
    view.push(Entry::Sep);
    view.push(item(Cmd::Merge, "Merge analog signals", None));
    view.push(item(Cmd::Split, "Split analog signals", None));
    view.push(item(Cmd::NewWindow, "New window", None));
    view.push(item(Cmd::CloseWindow, "Close the framed window", None));
    view.push(Entry::Sep);
    view.push(check(Cmd::Analysis, "Analysis panel"));
    view.push(check(Cmd::AnalysisPopped, "Analysis in its own window"));
    view.push(check(Cmd::Calculator, "Calculator panel"));
    view.push(check(Cmd::CalculatorPopped, "Calculator in its own window"));
    view.push(check(Cmd::Spectrum, "Spectrum panel"));
    view.push(check(Cmd::SpectrumPopped, "Spectrum in its own window"));
    view.push(check(Cmd::Eye, "Eye diagram panel"));
    view.push(check(Cmd::EyePopped, "Eye diagram in its own window"));
    view.push(check(Cmd::Versus, "X-Y plot panel"));
    view.push(check(Cmd::VersusPopped, "X-Y plot in its own window"));
    view.push(check(Cmd::BLanes, "B lanes (compared file)"));
    if !live {
        view.push(check(Cmd::LogX, "Log x (AC, DC)"));
    }
    let mut out: Vec<Menu> = vec![("File", file), ("View", view)];
    if live {
        out.push((
            "Debug",
            vec![
                item(Cmd::Step, "Step", Some(Key::F(10, false))),
                item(Cmd::StepN, "Step N time slots", None),
                item(Cmd::Continue, "Continue", Some(Key::F(5, false))),
                item(Cmd::Back, "Step back", Some(Key::F(10, true))),
                Entry::Sep,
                check(Cmd::Follow, "Follow the current time"),
                Entry::Sep,
                check(Cmd::TabConsole, "Console"),
                check(Cmd::TabPoints, "Breakpoints and watches"),
                check(Cmd::TabSource, "Source"),
                check(Cmd::DebugPopped, "Debug panel in its own window"),
                Entry::Sep,
                item(
                    Cmd::DeleteAll,
                    "Delete all breakpoints and watches",
                    None,
                ),
            ],
        ));
    }
    out.push(("Help", vec![item(Cmd::Help, "Keyboard and mouse…", None)]));
    out
}

/// The commands of a plan, in order.
#[cfg(test)]
pub fn cmds(plan: &[Menu]) -> Vec<Cmd> {
    plan.iter()
        .flat_map(|(_, es)| es.iter())
        .filter_map(|e| match e {
            Entry::Item { cmd, .. } => Some(*cmd),
            Entry::Sep => None,
        })
        .collect()
}

/// The menu bar of one window process: the native one on macOS (installed
/// in the first frame), nothing elsewhere (the egui menu bar is used).
#[derive(Default)]
pub struct Native {
    tried: bool,
    #[cfg(target_os = "macos")]
    menu: Option<macos::NativeMenu>,
}

impl Native {
    /// Whether the native menu bar is shown (installing it the first time).
    /// `RSVSIM_VISION_MENU=window` keeps the menu bar in the window.
    pub fn active(&mut self, ctx: &eframe::egui::Context, kind: Kind) -> bool {
        if !self.tried {
            self.tried = true;
            let off = std::env::var("RSVSIM_VISION_MENU")
                .is_ok_and(|v| v == "window");
            #[cfg(target_os = "macos")]
            if !off {
                match macos::NativeMenu::install(&plan(kind), ctx) {
                    Ok(m) => self.menu = Some(m),
                    Err(e) => eprintln!(
                        "rsvsim-vision: {e}; the menu bar stays in the window"
                    ),
                }
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (off, ctx, kind);
        }
        #[cfg(target_os = "macos")]
        return self.menu.is_some();
        #[cfg(not(target_os = "macos"))]
        false
    }

    /// The commands chosen in the native menu bar since the last call.
    pub fn activated(&self) -> Vec<Cmd> {
        #[cfg(target_os = "macos")]
        if let Some(m) = &self.menu {
            return m.activated();
        }
        Vec::new()
    }

    /// Show the window's state in the native menu bar. `typing`: a text
    /// field in some window has the keyboard (single-key shortcuts off).
    pub fn sync(
        &mut self,
        checked: &dyn Fn(Cmd) -> bool,
        enabled: &dyn Fn(Cmd) -> bool,
        typing: bool,
    ) {
        #[cfg(target_os = "macos")]
        if let Some(m) = &mut self.menu {
            m.sync(checked, enabled);
            m.set_plain_keys(!typing);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (checked, enabled, typing);
    }
}

fn typing_id() -> eframe::egui::Id {
    eframe::egui::Id::new("rsvsim-typing-elsewhere")
}

/// Note that a text field in this (separate) window has the keyboard; the
/// main window reads it in [`typing`] on its next frame.
pub fn note_typing(ctx: &eframe::egui::Context) {
    if ctx.wants_keyboard_input() {
        ctx.data_mut(|d| d.insert_temp(typing_id(), true));
    }
}

/// Whether a text field has the keyboard in the main window, or had it in a
/// separate window last frame (call once per main-window frame).
pub fn typing(ctx: &eframe::egui::Context) -> bool {
    let elsewhere =
        ctx.data_mut(|d| d.remove_temp::<bool>(typing_id()).unwrap_or(false));
    elsewhere || ctx.wants_keyboard_input()
}

/// Keep separate windows separate: stop macOS from making them tabs of the
/// main window (and from adding Show Tab Bar to the View menu). Call before
/// the first window opens.
pub fn no_window_tabs() {
    #[cfg(target_os = "macos")]
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        objc2_app_kit::NSWindow::setAllowsAutomaticWindowTabbing(false, mtm);
    }
}

#[cfg(target_os = "macos")]
pub mod macos {
    use super::{Cmd, Entry, Key, Menu};
    use muda::accelerator::{Accelerator, Code, KeyAccelerator, Modifiers};
    use muda::{
        CheckMenuItem, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu,
    };
    use std::collections::HashMap;
    use std::sync::mpsc;

    fn code(c: char) -> Option<Code> {
        Some(match c {
            'o' => Code::KeyO,
            's' => Code::KeyS,
            'w' => Code::KeyW,
            'q' => Code::KeyQ,
            _ => return None,
        })
    }

    fn fkey(n: u8) -> Option<Code> {
        Some(match n {
            5 => Code::F5,
            10 => Code::F10,
            _ => return None,
        })
    }

    pub fn accelerator(k: Key) -> Option<Accelerator> {
        match k {
            Key::Cmd(c) => {
                Some(Accelerator::new(Some(Modifiers::META), code(c)?))
            }
            Key::F(n, shift) => Some(Accelerator::new(
                shift.then_some(Modifiers::SHIFT),
                fkey(n)?,
            )),
            Key::Char(_) => None,
        }
    }

    /// A single-key accelerator (macOS shows `f` as F).
    pub fn char_key(c: char) -> KeyAccelerator {
        KeyAccelerator::new(
            None,
            muda::accelerator::Key::Character(c.to_string()),
        )
    }

    enum Item {
        Plain(MenuItem),
        Check(CheckMenuItem),
    }

    /// The menu bar, kept alive by the window.
    pub struct NativeMenu {
        _menu: muda::Menu,
        ids: HashMap<MenuId, Cmd>,
        items: Vec<(Item, Cmd, bool)>,
        events: mpsc::Receiver<MenuEvent>,
        /// Items with a single-key accelerator (index into `items`), and
        /// whether those keys are on.
        plain: Vec<(usize, char)>,
        plain_on: bool,
    }

    fn set_key(item: &Item, k: Option<KeyAccelerator>) {
        let _ = match item {
            Item::Plain(i) => i.set_key_accelerator(k),
            Item::Check(i) => i.set_key_accelerator(k),
        };
    }

    fn err(e: muda::Error) -> String {
        format!("menu bar: {e}")
    }

    impl NativeMenu {
        /// Build the menus of `plan` and make them the application's menu
        /// bar. Runs on the main thread, once `NSApplication` exists (in a
        /// frame).
        pub fn install(
            plan: &[Menu],
            ctx: &eframe::egui::Context,
        ) -> Result<NativeMenu, String> {
            // muda panics off the main thread: refuse instead
            if std::thread::current().name() != Some("main") {
                return Err(
                    "the menu bar must be built on the main thread".into()
                );
            }
            let menu = muda::Menu::new();
            let mut ids = HashMap::new();
            let mut items = Vec::new();
            let mut plain = Vec::new();
            let app = Submenu::new("rsvsim vision", true);
            let about = MenuItem::new("About rsvsim vision", true, None);
            ids.insert(about.id().clone(), Cmd::About);
            let settings = MenuItem::new(
                "Settings…",
                true,
                Some(Accelerator::new(Some(Modifiers::META), Code::Comma)),
            );
            ids.insert(settings.id().clone(), Cmd::Settings);
            let quit = MenuItem::new(
                "Quit rsvsim vision",
                true,
                accelerator(Key::Cmd('q')),
            );
            ids.insert(quit.id().clone(), Cmd::Quit);
            app.append(&about).map_err(err)?;
            app.append(&PredefinedMenuItem::separator()).map_err(err)?;
            app.append(&settings).map_err(err)?;
            app.append(&PredefinedMenuItem::separator()).map_err(err)?;
            app.append(&PredefinedMenuItem::hide(Some("Hide rsvsim vision")))
                .map_err(err)?;
            app.append(&PredefinedMenuItem::hide_others(None))
                .map_err(err)?;
            app.append(&PredefinedMenuItem::show_all(None))
                .map_err(err)?;
            app.append(&PredefinedMenuItem::separator()).map_err(err)?;
            app.append(&quit).map_err(err)?;
            menu.append(&app).map_err(err)?;
            for (title, entries) in plan {
                let sub = Submenu::new(*title, true);
                for e in entries {
                    match e {
                        Entry::Sep => {
                            sub.append(&PredefinedMenuItem::separator())
                                .map_err(err)?;
                        }
                        Entry::Item {
                            cmd,
                            label,
                            check,
                            key,
                        } => {
                            let acc = key.and_then(accelerator);
                            let item = if *check {
                                let it =
                                    CheckMenuItem::new(label, true, false, acc);
                                sub.append(&it).map_err(err)?;
                                ids.insert(it.id().clone(), *cmd);
                                Item::Check(it)
                            } else {
                                let it = MenuItem::new(label, true, acc);
                                sub.append(&it).map_err(err)?;
                                ids.insert(it.id().clone(), *cmd);
                                Item::Plain(it)
                            };
                            if let Some(Key::Char(c)) = key {
                                set_key(&item, Some(char_key(*c)));
                                plain.push((items.len(), *c));
                            }
                            items.push((item, *cmd, true));
                        }
                    }
                }
                if *title == "Help" {
                    sub.set_as_help_menu_for_nsapp();
                }
                menu.append(&sub).map_err(err)?;
            }
            // the Window menu macOS applications have
            let window = Submenu::new("Window", true);
            window
                .append(&PredefinedMenuItem::minimize(None))
                .map_err(err)?;
            window
                .append(&PredefinedMenuItem::fullscreen(None))
                .map_err(err)?;
            window
                .append(&PredefinedMenuItem::separator())
                .map_err(err)?;
            window
                .append(&PredefinedMenuItem::bring_all_to_front(None))
                .map_err(err)?;
            let n = menu.items().len();
            menu.insert(&window, n.saturating_sub(1)).map_err(err)?;
            window.set_as_windows_menu_for_nsapp();

            let (tx, rx) = mpsc::channel();
            let ctx = ctx.clone();
            MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
                let _ = tx.send(e);
                ctx.request_repaint();
            }));
            menu.init_for_nsapp();
            Ok(NativeMenu {
                _menu: menu,
                ids,
                items,
                events: rx,
                plain,
                plain_on: true,
            })
        }

        /// The commands chosen since the last call.
        pub fn activated(&self) -> Vec<Cmd> {
            let mut out = Vec::new();
            while let Ok(e) = self.events.try_recv() {
                if let Some(c) = self.ids.get(&e.id) {
                    out.push(*c);
                }
            }
            out
        }

        /// Switch the single-key accelerators on or off (off while typing).
        pub fn set_plain_keys(&mut self, on: bool) {
            if on == self.plain_on {
                return;
            }
            self.plain_on = on;
            for (i, c) in &self.plain {
                if let Some((item, _, _)) = self.items.get(*i) {
                    set_key(item, on.then(|| char_key(*c)));
                }
            }
        }

        /// Show the window's state: which items are on (`checked`, for check
        /// items) and which can be chosen now (`enabled`).
        pub fn sync(
            &mut self,
            checked: &dyn Fn(Cmd) -> bool,
            enabled: &dyn Fn(Cmd) -> bool,
        ) {
            for (it, cmd, was) in &mut self.items {
                let en = enabled(*cmd);
                match it {
                    Item::Plain(i) => {
                        if en != *was {
                            i.set_enabled(en);
                        }
                    }
                    Item::Check(i) => {
                        if en != *was {
                            i.set_enabled(en);
                        }
                        // a click toggles the item itself; show the state
                        let on = checked(*cmd);
                        if i.is_checked() != on {
                            i.set_checked(on);
                        }
                    }
                }
                *was = en;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_match_the_windows() {
        let waves = cmds(&plan(Kind::Waves));
        assert!(
            waves.contains(&Cmd::Open) && waves.contains(&Cmd::SaveSession)
        );
        assert!(!waves.contains(&Cmd::Step) && waves.contains(&Cmd::LogX));
        let live = cmds(&plan(Kind::Live));
        assert!(
            !live.contains(&Cmd::Open) && !live.contains(&Cmd::SaveSession)
        );
        assert!(live.contains(&Cmd::Step) && live.contains(&Cmd::DebugPopped));
        // Help is last (macOS puts the Window menu before it)
        for k in [Kind::Waves, Kind::Live] {
            assert_eq!(plan(k).last().map(|m| m.0), Some("Help"));
        }
    }

    #[test]
    fn keys_are_native() {
        // ⌘O/⌘S, the debugger's function keys and the window's single keys
        let mut keys = Vec::new();
        for (_, es) in plan(Kind::Live).iter().chain(plan(Kind::Waves).iter()) {
            for e in es {
                if let Entry::Item { key: Some(k), .. } = e {
                    keys.push(*k);
                }
            }
        }
        for k in &keys {
            assert!(
                matches!(
                    k,
                    Key::Cmd('o' | 's' | 'w')
                        | Key::F(5 | 10, _)
                        | Key::Char('+' | '-' | 'f' | 'z' | 'b')
                ),
                "{k:?}"
            );
        }
        #[cfg(target_os = "macos")]
        for k in keys {
            assert!(
                matches!(k, Key::Char(_)) || macos::accelerator(k).is_some(),
                "{k:?}"
            );
        }
    }
}
