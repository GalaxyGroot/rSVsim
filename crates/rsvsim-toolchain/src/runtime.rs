//! Verilator's own C++ files are the same in every project: an object
//! compiled for one is kept in the user's cache folder and copied for the
//! next one that compiles it the same way.
//!
//! Anything that goes wrong here only means compiling again.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

use crate::{
    cxx::Compiler,
    driver::{CompileJob, parse_depfile, stamp_text},
    makejson::SourceGroup,
};

/// Objects older than this are removed when a new one comes.
const KEEP: Duration = Duration::from_secs(30 * 24 * 3600);

pub struct Runtime {
    dir: PathBuf,
    mdir: PathBuf,
}

impl Runtime {
    /// Objects in `cache`, for a project with Verilator's output in `mdir`.
    pub fn new(cache: &Path, mdir: &Path) -> Self {
        Runtime {
            dir: cache.join("runtime"),
            mdir: mdir.to_path_buf(),
        }
    }

    /// How `job` is compiled, without the project's own folder, which the
    /// runtime does not read; and the folder for the result.
    fn entry(
        &self,
        compiler: &Compiler,
        job: &CompileJob,
    ) -> (String, PathBuf) {
        let own = self.mdir.to_string_lossy();
        let args: Vec<String> = job
            .args
            .iter()
            .map(|a| a.replace(&*own, "<mdir>"))
            .collect();
        let mut how = stamp_text(&compiler.path, &args);
        how.push_str(&compiler.version);
        how.push('\n');
        how.push_str(&state(&compiler.path).unwrap_or_default());
        // FNV-1a: the name only has to differ, `how` is compared
        let hash = how.bytes().fold(0xcbf29ce484222325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
        });
        (how, self.dir.join(format!("{hash:016x}")))
    }

    /// Copies the object for `job` if there is one from the same files.
    pub fn fetch(&self, compiler: &Compiler, job: &CompileJob) -> bool {
        if job.group != SourceGroup::Global {
            return false;
        }
        let (how, dir) = self.entry(compiler, job);
        let copy = || -> io::Result<bool> {
            if fs::read_to_string(dir.join("how"))? != how {
                return Ok(false);
            }
            let deps = fs::read_to_string(dir.join("d"))?;
            if files(&deps) != Some(fs::read_to_string(dir.join("files"))?) {
                return Ok(false);
            }
            // written, not copied with its time: it must be newer than the
            // files it comes from, and older than the program linked from it
            fs::write(&job.object, fs::read(dir.join("o"))?)?;
            fs::write(job.object.with_extension("d"), deps)?;
            let stamp = job.object.with_extension("cmd");
            fs::write(stamp, stamp_text(&compiler.path, &job.args))?;
            Ok(true)
        };
        copy().unwrap_or(false)
    }

    /// Keeps the object that `job` has made.
    pub fn keep(&self, compiler: &Compiler, job: &CompileJob) {
        if job.group != SourceGroup::Global {
            return;
        }
        let (how, dir) = self.entry(compiler, job);
        let store = || -> io::Result<()> {
            let deps = fs::read_to_string(job.object.with_extension("d"))?;
            let own = parse_depfile(&deps)
                .iter()
                .any(|d| d.is_relative() || d.starts_with(&self.mdir));
            let Some(files) = files(&deps).filter(|_| !own) else {
                return Ok(());
            };
            fs::create_dir_all(&self.dir)?;
            self.remove_old();
            // complete or not there: another build may be reading
            let new = tempfile::tempdir_in(&self.dir)?;
            fs::write(new.path().join("how"), how)?;
            fs::write(new.path().join("d"), deps)?;
            fs::write(new.path().join("files"), files)?;
            fs::write(new.path().join("o"), fs::read(&job.object)?)?;
            let _ = fs::remove_dir_all(&dir);
            fs::rename(new.path(), &dir)
        };
        let _ = store();
    }

    fn remove_old(&self) {
        for e in fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let age = e.metadata().and_then(|m| m.modified()).ok();
            if age.and_then(|t| t.elapsed().ok()).is_some_and(|a| a > KEEP) {
                let _ = fs::remove_dir_all(e.path());
            }
        }
    }
}

/// The size and time of a file.
fn state(path: &Path) -> Option<String> {
    let m = fs::metadata(path).ok()?;
    let t = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(format!("{} {}", m.len(), t.as_nanos()))
}

/// The files that a dependency file names, with their sizes and times.
fn files(deps: &str) -> Option<String> {
    let deps = parse_depfile(deps);
    let one = |p: &PathBuf| Some(format!("{} {}\n", state(p)?, p.display()));
    (!deps.is_empty()).then(|| deps.iter().map(one).collect())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cxx::CxxKind;

    #[test]
    fn an_object_is_shared_until_a_file_or_an_option_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let at = |p: &str| tmp.path().join(p);
        fs::create_dir_all(at("inc")).unwrap();
        fs::write(at("inc/a.cpp"), "one").unwrap();
        let compiler = Compiler {
            path: at("inc/c++"),
            kind: CxxKind::Gcc,
            version: "13".into(),
            coroutines: true,
            coroutine_flags: Vec::new(),
            vcvars: None,
            problem: None,
        };
        let job = |project: &str, flag: &str, group| {
            let mdir = at(project);
            fs::create_dir_all(&mdir).unwrap();
            let object = mdir.join("a.o");
            let args = vec![
                format!("-I{}", mdir.display()),
                flag.into(),
                object.display().to_string(),
            ];
            let source = at("inc/a.cpp");
            let job = CompileJob {
                source,
                object,
                group,
                args,
            };
            (Runtime::new(&at("cache"), &mdir), job)
        };
        let global = SourceGroup::Global;
        let source = at("inc/a.cpp").display().to_string().replace(' ', "\\ ");
        let compile = |j: &CompileJob| {
            fs::write(&j.object, "object").unwrap();
            let deps = format!("a.o: {source}\n");
            fs::write(j.object.with_extension("d"), deps).unwrap();
        };

        let (r, j) = job("p1", "-Os", global);
        assert!(!r.fetch(&compiler, &j));
        compile(&j);
        r.keep(&compiler, &j);
        // another project: the same object, up to date
        let (r, j) = job("p2", "-Os", global);
        assert!(r.fetch(&compiler, &j));
        assert_eq!(fs::read_to_string(&j.object).unwrap(), "object");
        assert!(crate::driver::is_up_to_date(&j, &compiler.path));
        // other options, or generated code
        let (r, j) = job("p3", "-O0", global);
        assert!(!r.fetch(&compiler, &j));
        let (r, j) = job("p3", "-Os", SourceGroup::Fast);
        assert!(!r.fetch(&compiler, &j));
        // the runtime itself changed
        fs::write(at("inc/a.cpp"), "changed").unwrap();
        let (r, j) = job("p4", "-Os", global);
        assert!(!r.fetch(&compiler, &j));
        // what reads the project's own files is not shared
        let own = at("p4/own.h");
        fs::write(&own, "").unwrap();
        fs::write(&j.object, "object").unwrap();
        let own = own.display().to_string().replace(' ', "\\ ");
        let deps = format!("a.o: {source} {own}\n");
        fs::write(j.object.with_extension("d"), deps).unwrap();
        r.keep(&compiler, &j);
        assert!(!r.fetch(&compiler, &j));
    }
}
