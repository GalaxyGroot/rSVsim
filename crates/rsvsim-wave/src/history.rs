//! The debugger's `history` command, for the terminal and the console of
//! `rsvsim-vision`: the commands typed, listed or saved to a file.

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

pub const USAGE: &str =
    "use `history` or `history save [-commands] [-force] FILE`";

#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    List,
    Save {
        path: PathBuf,
        /// Only the commands, without what they printed.
        commands: bool,
        /// Replace a file that exists.
        force: bool,
    },
}

/// The words of `text`; quotes keep spaces, `\` is part of a name.
fn words(text: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    for c in text.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.get_or_insert_default().push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => out.extend(word.take()),
            None => word.get_or_insert_default().push(c),
        }
    }
    if quote.is_some() {
        return Err("a quote isn't closed".into());
    }
    out.extend(word);
    Ok(out)
}

/// `~/x` in the home folder.
fn home(path: &str) -> PathBuf {
    let rest = path
        .strip_prefix("~/")
        .or_else(|| path.strip_prefix("~\\").filter(|_| cfg!(windows)));
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    match (rest, std::env::var_os(var)) {
        (Some(rest), Some(h)) => Path::new(&h).join(rest),
        _ => PathBuf::from(path),
    }
}

/// The request in a command line; `None` when it isn't `history`.
pub fn parse(line: &str) -> Option<Result<Request, String>> {
    let line = line.trim();
    let (cmd, rest) =
        line.split_once(char::is_whitespace).unwrap_or((line, ""));
    (cmd == "history").then(|| request(rest))
}

fn request(rest: &str) -> Result<Request, String> {
    let words = words(rest)?;
    let Some((op, args)) = words.split_first() else {
        return Ok(Request::List);
    };
    if op != "save" {
        return Err(USAGE.into());
    }
    let (mut commands, mut force, mut file) = (false, false, None);
    for a in args {
        match a.as_str() {
            "-commands" => commands = true,
            "-force" => force = true,
            _ if file.is_none() && !a.is_empty() && !a.starts_with('-') => {
                file = Some(home(a));
            }
            _ => return Err(USAGE.into()),
        }
    }
    Ok(Request::Save {
        path: file.ok_or(USAGE)?,
        commands,
        force,
    })
}

/// The commands, numbered.
pub fn list<'a>(commands: impl Iterator<Item = &'a str>) -> Vec<String> {
    (1..)
        .zip(commands)
        .map(|(i, c)| format!("{i:>6}  {c}"))
        .collect()
}

/// The commands to run again, one per line, without `history` itself.
pub fn script<'a>(commands: impl Iterator<Item = &'a str>) -> String {
    commands
        .filter(|c| parse(c).is_none())
        .map(|c| format!("{c}\n"))
        .collect()
}

/// Write `text` to `path` and say where; a file that exists is replaced only
/// with `force`.
pub fn save(path: &Path, text: &str, force: bool) -> Result<String, String> {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.into());
    let shown = path.display();
    let mut open = std::fs::OpenOptions::new();
    open.write(true);
    if force {
        open.create(true).truncate(true);
    } else {
        open.create_new(true);
    }
    match open
        .open(&path)
        .and_then(|mut f| f.write_all(text.as_bytes()))
    {
        Ok(()) => Ok(format!("saved {shown}")),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            Err(format!("{shown} exists; add -force to replace it"))
        }
        Err(e) => Err(format!("can't write {shown}: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests() {
        assert_eq!(parse("step 5"), None);
        assert_eq!(parse("historyx"), None);
        assert_eq!(parse(" history "), Some(Ok(Request::List)));
        let save = |path: &str, commands, force| {
            Some(Ok(Request::Save {
                path: path.into(),
                commands,
                force,
            }))
        };
        assert_eq!(parse("history save a.txt"), save("a.txt", false, false));
        assert_eq!(
            parse(r#"history save -force -commands "D:\my logs\a.txt""#),
            save(r"D:\my logs\a.txt", true, true)
        );
        for bad in ["history save", "history save a b", "history -x"] {
            assert!(matches!(parse(bad), Some(Err(_))), "{bad}");
        }
        assert!(matches!(parse("history save \"a"), Some(Err(_))));
    }

    #[test]
    fn a_file_is_not_replaced_by_accident() {
        let name = format!("rsvsim-history-{}.txt", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_file(&path);
        let cmds = ["step", "history", "until 5ns"];
        let text = script(cmds.into_iter());
        assert_eq!(text, "step\nuntil 5ns\n");
        assert!(save(&path, &text, false).unwrap().starts_with("saved "));
        assert!(save(&path, "x", false).unwrap_err().contains("-force"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        save(&path, "x", true).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "x");
        std::fs::remove_file(&path).unwrap();
    }
}
