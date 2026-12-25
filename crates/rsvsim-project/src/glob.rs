//! A small glob for `sources`: `*` and `?` within one path part, and `**`
//! for any number of folders. Results are sorted per pattern, so builds are
//! reproducible. Hidden folders, `build` and `target` are not searched by `**`.

use std::{
    fs,
    path::{Component, Path, PathBuf},
};

/// Expand `pattern` relative to `root`. A pattern without wildcards returns
/// the path if it exists (an empty list otherwise).
pub fn expand(root: &Path, pattern: &str) -> Result<Vec<PathBuf>, String> {
    let pattern = pattern.replace('\\', "/");
    let path = Path::new(&pattern);
    let mut base = if path.is_absolute() {
        PathBuf::new()
    } else {
        root.to_path_buf()
    };
    let mut parts: Vec<String> = Vec::new();
    for c in path.components() {
        match c {
            Component::Prefix(_) | Component::RootDir => {
                base.push(c.as_os_str());
            }
            Component::CurDir => {}
            Component::ParentDir if parts.is_empty() => base.push(".."),
            Component::ParentDir => {
                return Err(format!(
                    "`..` after a wildcard is not supported: {pattern}"
                ));
            }
            Component::Normal(s) => {
                let s = s.to_string_lossy().into_owned();
                if parts.is_empty() && !has_wildcard(&s) {
                    base.push(&s);
                } else {
                    parts.push(s);
                }
            }
        }
    }
    if parts.is_empty() {
        return Ok(if base.exists() {
            vec![base]
        } else {
            Vec::new()
        });
    }
    let mut out = Vec::new();
    walk(&base, &parts, &mut out);
    out.sort();
    out.dedup();
    Ok(out)
}

fn has_wildcard(s: &str) -> bool {
    s.contains(['*', '?'])
}

fn skipped_dir(name: &str) -> bool {
    name.starts_with('.') || name == "build" || name == "target"
}

fn walk(dir: &Path, parts: &[String], out: &mut Vec<PathBuf>) {
    let Some((first, rest)) = parts.split_first() else {
        return;
    };
    if first == "**" {
        // zero folders
        walk(dir, rest, out);
        for e in read_sorted(dir) {
            let name = e.file_name().map(|n| n.to_string_lossy().into_owned());
            if e.is_dir() && name.is_some_and(|n| !skipped_dir(&n)) {
                walk(&e, parts, out);
            }
        }
        return;
    }
    for e in read_sorted(dir) {
        let Some(name) =
            e.file_name().map(|n| n.to_string_lossy().into_owned())
        else {
            continue;
        };
        if !matches(first, &name) {
            continue;
        }
        if rest.is_empty() {
            if e.is_file() {
                out.push(e);
            }
        } else if e.is_dir() {
            walk(&e, rest, out);
        }
    }
}

fn read_sorted(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    v.sort();
    v
}

/// `*` and `?` matching within one name.
pub fn matches(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    let (mut pi, mut ni) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_matching() {
        assert!(matches("*.sv", "a.sv"));
        assert!(matches("*", ""));
        assert!(matches("a?c*.v", "abcdef.v"));
        assert!(!matches("*.sv", "a.svh"));
        assert!(!matches("a?c", "ac"));
    }

    #[test]
    fn expansion() {
        let d = tempfile::tempdir().unwrap();
        for f in [
            "a.sv",
            "b.v",
            "x/c.sv",
            "x/y/d.sv",
            "build/e.sv",
            ".git/f.sv",
        ] {
            let p = d.path().join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "").unwrap();
        }
        let rel = |v: Vec<PathBuf>| -> Vec<String> {
            v.iter()
                .map(|p| {
                    p.strip_prefix(d.path())
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/")
                })
                .collect()
        };
        assert_eq!(rel(expand(d.path(), "*.sv").unwrap()), ["a.sv"]);
        assert_eq!(
            rel(expand(d.path(), "**/*.sv").unwrap()),
            ["a.sv", "x/c.sv", "x/y/d.sv"]
        );
        assert_eq!(rel(expand(d.path(), "x/**/d.sv").unwrap()), ["x/y/d.sv"]);
        assert_eq!(rel(expand(d.path(), "b.v").unwrap()), ["b.v"]);
        assert!(expand(d.path(), "nope.sv").unwrap().is_empty());
        // an explicit path into build/ still works
        assert_eq!(
            rel(expand(d.path(), "build/*.sv").unwrap()),
            ["build/e.sv"]
        );
    }
}
