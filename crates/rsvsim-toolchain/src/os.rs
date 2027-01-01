//! Small operating-system helpers: the home folder, PATH search, Linux
//! distribution, and today's date. Everything here works on Windows, Linux
//! and macOS.

use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

/// The user's home folder: `HOME`, or `USERPROFILE` on Windows.
pub fn home_dir() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    env::var_os(var)
        .or_else(|| env::var_os("HOME"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// `~/.cache/rsvsim`: in the home folder because Docker Desktop and Docker
/// from a snap can't mount every temporary folder.
pub fn cache_dir() -> Option<PathBuf> {
    Some(home_dir()?.join(".cache").join("rsvsim"))
}

/// The folders in `PATH`, after `prepend`.
pub fn search_dirs(prepend: &[PathBuf]) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = prepend.to_vec();
    if let Some(path) = env::var_os("PATH") {
        dirs.extend(env::split_paths(&path));
    }
    dirs
}

/// `PATH` with `prepend` in front, for running tools.
pub fn path_with(prepend: &[PathBuf]) -> Option<OsString> {
    env::join_paths(search_dirs(prepend)).ok()
}

/// The executable file name for `name` on this OS (`name.exe` on Windows).
pub fn exe_name(name: &str) -> String {
    if cfg!(windows) && !name.to_ascii_lowercase().ends_with(".exe") {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// True if `path` is a file that can be run.
pub fn is_executable(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Find `name` in `dirs`, like `which`.
pub fn find_in(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let file = exe_name(name);
    dirs.iter()
        .map(|d| d.join(&file))
        .find(|p| is_executable(p))
}

/// Run a program and return its trimmed stdout, if it succeeds.
pub fn output_of(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// `ID` and `ID_LIKE` from `/etc/os-release` (Linux), lowercased.
pub fn linux_distro_ids() -> Vec<String> {
    let Ok(text) = std::fs::read_to_string("/etc/os-release") else {
        return Vec::new();
    };
    distro_ids_from(&text)
}

fn distro_ids_from(text: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        if k == "ID" || k == "ID_LIKE" {
            let v = v.trim().trim_matches('"').to_ascii_lowercase();
            ids.extend(v.split_whitespace().map(str::to_string));
        }
    }
    ids
}

/// Today's date (UTC) as `YYYY-MM-DD`.
pub fn today() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    civil_date(secs / 86_400)
}

/// Days since 1970-01-01 to `YYYY-MM-DD` (Howard Hinnant's algorithm).
fn civil_date(days: u64) -> String {
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(civil_date(0), "1970-01-01");
        assert_eq!(civil_date(20_445), "2025-12-23");
        assert_eq!(civil_date(11_016), "2000-02-29");
    }

    #[test]
    fn os_release() {
        let ids =
            distro_ids_from("NAME=\"Ubuntu\"\nID=ubuntu\nID_LIKE=debian\n");
        assert_eq!(ids, ["ubuntu", "debian"]);
        let ids =
            distro_ids_from("ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\n");
        assert_eq!(ids, ["rocky", "rhel", "centos", "fedora"]);
    }
}
