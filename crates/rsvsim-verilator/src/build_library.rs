// Copyright (C) 2024 Ethan Uppal.
//
// This Source Code Form is subject to the terms of the Mozilla Public License,
// v. 2.0. If a copy of the MPL was not distributed with this file, You can
// obtain one at https://mozilla.org/MPL/2.0/.
//
// Modified for rSVsim, 2026-12-23: copied from Marlin 0.21.1 and renamed
// marlin_* crates to rsvsim_*. P3: `build_library` now uses rSVsim's build
// driver (`rsvsim_toolchain::driver`: verilator_bin + `--make json` + its own
// parallel compile and link) instead of `verilator --build` (Perl + make) and
// a GNU/Apple `-whole-archive` link. See rSVsim/docs/plan.md.
// 2026-12-31: uses the compiled copies of Verilator's runtime that projects
// share.

//! See the documentation for [`build_library`].

use std::{fmt::Write, fs, path::PathBuf};

use camino::{Utf8Path, Utf8PathBuf};
use snafu::prelude::*;

use rsvsim_toolchain::{
    driver::{self, BuildRequest, Output, VerilatorBin},
    makejson::MakeJson,
    rc::{Config, LoadContext, process_env},
    select,
};

use crate::{
    CxxStandard, MangledVerilatorNameRef, PortDirection, VerilatedModelConfig,
    VerilatorRuntimeOptions, VerilatorVersion,
    compute_edata_word_count_from_width_not_msb,
    dpi::DpiFunction,
    error::VerilatorError,
    ffi_names::{
        self, DPI_INIT_CALLBACK, TRACE_CLOSE_AND_DELETE, TRACE_DUMP,
        TRACE_EVER_ON, TRACE_FLUSH, TRACE_OPEN_NEXT,
    },
    tracing::Waveform,
    types, verilator_version,
};

fn build_ffi_for_tracing(
    buffer: &mut String,
    top_module_mangled: MangledVerilatorNameRef,
    waveform: Waveform,
) -> Result<(), VerilatorError> {
    let open_trace = ffi_names::open_trace(top_module_mangled.as_str());
    let waveform_class = match waveform {
        Waveform::Vcd => "VerilatedVcdC",
        Waveform::Fst => "VerilatedFstC",
    };
    let open_next_body = match waveform {
        Waveform::Vcd => "trace->openNext(increment_filename);",
        Waveform::Fst => "/* does not exist */",
    };

    let trace_levels = 99;
    writeln!(
        buffer,
        r#"
    void {TRACE_EVER_ON}(bool everOn) {{
        Verilated::traceEverOn(everOn);
    }}

    #include <stdio.h>
    {waveform_class}* {open_trace}(V{top_module_mangled}* top, const char* path) {{
        {waveform_class}* trace = new {waveform_class};
        top->trace(trace, {trace_levels});
        trace->open(path);
        return trace;
    }}

    void {TRACE_DUMP}({waveform_class}* trace, uint64_t timestamp) {{
        trace->dump(timestamp);
    }}

    void {TRACE_OPEN_NEXT}({waveform_class}* trace, bool increment_filename) {{
        {open_next_body}
    }}

    void {TRACE_FLUSH}({waveform_class}* trace) {{
        trace->flush();
    }}

    void {TRACE_CLOSE_AND_DELETE}({waveform_class}* trace) {{
        trace->close();
        delete trace;
    }}
"#
    )
    .whatever_context("Failed to format tracing FFI")?;

    Ok(())
}

/// Writes `extern "C"` C++ bindings for a Verilator model with the given name
/// (`top_module`) and signature (`ports`) to the given artifact directory
/// `artifact_directory`, returning the path to the C++ file containing the FFI
/// wrappers.
///
/// # Accessible Functions
///
/// The FFI wrappers for creating ([`ffi_names::new_top`]) and deleting
/// ([`ffi_names::delete_top`]) the model are wrappers of C++
/// `new` and `delete`, where the deletion is of the pointer created with `new`
/// in the former function. See §18.6 "Dynamic memory management" of the C++14
/// standard draft for specific semantics to translate into Rust safety
/// comments.
///
/// The wrappers reading ([`ffi_names::read_port`]) and writing
/// ([`ffi_names::pin_port`]) ports directly read and write to class members of
/// the ppointer created with `new in the FFI creation wrapper.
///
/// The wrapper for evaluating the model ([`ffi_names::top_eval`]) simply calls
/// `eval` \[1\].
///
/// \[1\]: https://verilator.org/guide/latest/connecting.html#wrappers-and-model-evaluation-loop
fn build_ffi(
    artifact_directory: &Utf8Path,
    top_module_mangled: MangledVerilatorNameRef,
    ports: &[(&str, usize, usize, PortDirection)],
    enable_tracing: Option<Waveform>,
    verilator_version: VerilatorVersion,
) -> Result<Utf8PathBuf, VerilatorError> {
    let ffi_wrappers = artifact_directory.join("ffi.cpp");

    let mut buffer = String::new();

    if let Some(waveform) = enable_tracing {
        buffer.push_str(match waveform {
            Waveform::Vcd => "#include \"verilated_vcd_c.h\"\n",
            Waveform::Fst => "#include \"verilated_fst_c.h\"\n",
        });
        buffer.push_str("#include <stdint.h>\n");
    }

    let new_top = ffi_names::new_top(top_module_mangled.as_str());
    let top_eval = ffi_names::top_eval(top_module_mangled.as_str());
    let delete_top = ffi_names::delete_top(top_module_mangled.as_str());

    writeln!(
        &mut buffer,
        r#"
#include <cstring> // std::memcpy
#include "verilated.h"
#include "V{top_module_mangled}.h"

extern "C" {{
    // rSVsim fix: one VerilatedContext per model. With the shared global
    // context, every model ever created stays registered for tracing (the
    // callback holds `this` and is never removed), so opening a trace after
    // a model was freed used a dangling pointer, and a second traced model
    // aborted ("The same model has already been added").
    void* {new_top}() {{
        VerilatedContext* context = new VerilatedContext;
        context->traceEverOn(true); // was set on the global context only
        return new V{top_module_mangled}{{context}};
    }}

    
    void {top_eval}(V{top_module_mangled}* top) {{
        top->eval();
    }}

    void {delete_top}(V{top_module_mangled}* top) {{
        VerilatedContext* context = top->contextp(); // rSVsim fix: see above
        delete top;
        delete context;
    }}
"#
    )
    .whatever_context("Failed to format utility FFI")?;

    for (port, msb, lsb, direction) in ports {
        let width = msb - lsb + 1;
        let macro_prefix = match direction {
            PortDirection::Input => "VL_IN",
            PortDirection::Output => "VL_OUT",
            PortDirection::Inout => "VL_INOUT",
        };
        let macro_suffix = if width <= 8 {
            "8"
        } else if width <= 16 {
            "16"
        } else if width <= 32 {
            ""
        } else if width <= 64 {
            "64"
        } else {
            "W"
        };
        // Computes the C++ type for the port suitable for use in function
        // parameters and return types.
        let const_type_macro = |name: Option<&str>| {
            let name_or_empty = name.unwrap_or("/* return value */");
            if width <= 64 {
                format!(
                    "{macro_prefix}{macro_suffix}({name_or_empty}, {msb}, {lsb})",
                )
            } else {
                format!(
                    "const {}* {name_or_empty}",
                    if verilator_version >= verilator_version!(5 050) {
                        "EData"
                    } else {
                        "WData"
                    }
                )
            }
        };

        let pin_port = ffi_names::pin_port(top_module_mangled.as_str(), port);
        let read_port = ffi_names::read_port(top_module_mangled.as_str(), port);

        match direction {
            PortDirection::Input | PortDirection::Inout => {
                let input_type = const_type_macro(Some("new_value"));
                let pin_code = if width <= 64 {
                    format!("top->{port} = new_value;")
                } else {
                    let to_pointer =
                    // https://github.com/verilator/verilator/pull/7642
                    if verilator_version >= verilator_version!(5 052) { ".data()" } else { "" };
                    let word_count =
                        compute_edata_word_count_from_width_not_msb(width);
                    let bytes_to_copy = word_count * size_of::<types::EData>();
                    // https://en.cppreference.com/w/cpp/string/byte/memcpy
                    format!(
                        "std::memcpy(top->{port}{to_pointer}, new_value, {bytes_to_copy});"
                    )
                };
                writeln!(
                    &mut buffer,
                    r#"
    void {pin_port}(V{top_module_mangled}* top, {input_type}) {{
        {pin_code}
    }}
            "#
                )
                .whatever_context("Failed to format input port FFI")?;
            }
            PortDirection::Output => {
                let to_pointer_if_wide =
                    if width > 64 { ".data()" } else { "" };
                let return_type = const_type_macro(None);
                writeln!(
                    &mut buffer,
                    r#"
    {return_type} {read_port}(V{top_module_mangled}* top) {{
        return top->{port}{to_pointer_if_wide};
    }}
            "#
                )
                .whatever_context("Failed to format output port FFI")?;
            }
        }
    }

    if let Some(waveform) = enable_tracing {
        build_ffi_for_tracing(&mut buffer, top_module_mangled, waveform)
            .whatever_context(
                "Failed to generate FFI bindings to Verilator tracing APIs",
            )?;
    }

    writeln!(&mut buffer, "}} // extern \"C\"")
        .whatever_context("Failed to format ending brace")?;

    fs::write(&ffi_wrappers, buffer)
        .whatever_context("Failed to write FFI wrappers file")?;

    Ok(ffi_wrappers)
}

/// Sets up the DPI artifacts directory and generates DPI function bindings if
/// needed, returning:
/// 1. `Some` DPI bindings file to compile in (or `None` if there are no DPI
///    functions in the first place)
/// 2. Whether there was a regeneration of any kind
///
/// This function is a nop if `dpi_functions.is_empty()`.
fn bind_dpi_if_needed(
    top_module_mangled: MangledVerilatorNameRef,
    dpi_functions: &[&'static dyn DpiFunction],
    dpi_artifact_directory: &Utf8Path,
) -> Result<(Option<Utf8PathBuf>, bool), VerilatorError> {
    if dpi_functions.is_empty() {
        return Ok((None, false));
    }

    let dpi_file_absolute_path = dpi_artifact_directory.join("dpi.cpp");
    // rSVsim: the driver compiles this file itself, so no path relative to
    // -Mdir (Verilator bug #5226) is needed.
    let dpi_file = dpi_file_absolute_path.clone();

    let file_code = format!(
        "#include \"svdpi.h\"
#include \"V{}__Dpi.h\"
#include <stdint.h>
{}
extern \"C\" void {DPI_INIT_CALLBACK}(void** callbacks) {{
{}
}}",
        top_module_mangled,
        dpi_functions
            .iter()
            .map(|dpi_function| {
                let name = dpi_function.name();
                let signature = dpi_function
                    .signature()
                    .iter()
                    .map(|(name, ty)| format!("{ty} {name}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let arguments = dpi_function
                    .signature()
                    .iter()
                    .map(|(name, _)| name.to_owned())
                    .collect::<Vec<_>>()
                    .join(",");
                format!(
                    "static void (*rust_{name})({signature});
extern \"C\" void {name}({signature}) {{
    rust_{name}({arguments});
}}"
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
        dpi_functions
            .iter()
            .enumerate()
            .map(|(i, dpi_function)| {
                let signature = dpi_function
                    .signature()
                    .iter()
                    .map(|(name, ty)| format!("{ty} {name}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(
                    "   rust_{} = ( void(*)({}) ) callbacks[{}];",
                    dpi_function.name(),
                    signature,
                    i
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
    );

    // only rebuild if there's been a change
    if fs::read_to_string(&dpi_file_absolute_path)
        .map(|current_file_code| current_file_code == file_code)
        .unwrap_or(false)
    {
        return Ok((Some(dpi_file), false));
    }

    fs::write(dpi_artifact_directory.join("dpi.cpp"), file_code)
        .whatever_context(format!(
        "Failed to write DPI function wrapper code to {dpi_file_absolute_path}"
    ))?;

    Ok((Some(dpi_file), true))
}

/// Returns `Ok(true)` when the library doesn't exist, or when a source file
/// or any input Verilator read (includes, from the `--make json` file's
/// `deps`) is newer than the library.
///
/// rSVsim fix: Marlin compared against the obj_dir folder's modification time
/// and ignored `include`d files.
fn needs_verilator_rebuild(
    source_files: &[Utf8PathBuf],
    library_path: &Utf8Path,
    json_path: &Utf8Path,
) -> Result<bool, VerilatorError> {
    let mtime =
        |p: &std::path::Path| fs::metadata(p).and_then(|m| m.modified()).ok();
    let Some(last_built) = mtime(library_path.as_std_path()) else {
        return Ok(true);
    };
    let Ok(json) = MakeJson::read(json_path.as_std_path()) else {
        return Ok(true);
    };
    let inputs = source_files
        .iter()
        .map(|s| s.as_std_path().to_path_buf())
        .chain(json.sources.deps);
    for input in inputs {
        match mtime(&input) {
            Some(t) if t <= last_built => {}
            _ => return Ok(true),
        }
    }
    Ok(false)
}

/// The settings from `.rsvsimrc` (an unreadable file is reported).
fn rc_config() -> Result<Config, VerilatorError> {
    let env = process_env;
    let ctx = LoadContext::from_process(&env);
    match Config::load(&ctx) {
        Ok(c) => Ok(c),
        Err(e) => {
            whatever!("Failed to read .rsvsimrc: {e}");
        }
    }
}

/// Find `verilator_bin` (rSVsim never runs the Perl `verilator` wrapper).
/// The default `verilator_executable` ("verilator") means: `tools.verilator`
/// from `.rsvsimrc`, else detection; anything else is used as given.
pub(crate) fn resolve_verilator(
    verilator_executable: &std::ffi::OsStr,
) -> Result<VerilatorBin, VerilatorError> {
    let config = rc_config()?;
    let explicit = verilator_executable.to_str().filter(|s| *s != "verilator");
    let mut notes = Vec::new();
    match select::verilator(&config, explicit, &mut notes) {
        Ok(v) => Ok(v),
        Err(e) => {
            whatever!("{e}");
        }
    }
}

/// Builds a dynamic library using Verilator serving as the runtime for the
/// specified Verilog module. If DPI functions are given, `rustc` compiles them
/// before they are linked with the library.
///
/// First, we set up the artifact directories (let us assume the top-level
/// directory is called "artifacts"):
/// ```text
/// artifacts/
/// ├─ ffi/
/// ├─ obj_dir/
/// ├─ dpi/
/// ```
///
/// If there are any DPI functions, we (re)build them (see
/// [`build_dpi_if_needed`]). It is important that this function is a nop when
/// there no DPI functions because invoking `rustc` takes a long time.
///
/// Then, if the DPI files were rebuilt, any Verilog source code has been
/// edited, or the `options` force rebuilding, we proceed in (re)building the
/// dynamic library. Otherwise, the function returns the library path
/// immediately here.
///
/// Next, the FFI wrappers are rebuilt (although we could probably be smarter
/// about this and only rebuild if the module's source file was edited).
///
/// Finally, rSVsim's build driver runs `verilator_bin --make json`, compiles
/// the generated C++ plus the FFI (and DPI) wrappers in parallel and links the
/// shared library; we return its path and whether it was rebuilt.
///
/// This function is not thread-safe; the `artifact_directory` must be guarded.
///
/// See [`build_ffi`] for specific information on the functions accessible in
/// the returned library.
#[allow(clippy::too_many_arguments)]
pub fn build_library(
    source_files: &[Utf8PathBuf],
    verilator: &VerilatorBin,
    include_directories: &[Utf8PathBuf],
    dpi_functions: &[&'static dyn DpiFunction],
    top_module: &str,
    top_module_mangled: MangledVerilatorNameRef,
    ports: &[(&str, usize, usize, PortDirection)],
    artifact_directory: &Utf8Path,
    options: &VerilatorRuntimeOptions,
    config: &VerilatedModelConfig,
    verilator_version: VerilatorVersion,
    on_rebuild: impl FnOnce() -> Result<(), VerilatorError>,
) -> Result<(Utf8PathBuf, bool), VerilatorError> {
    let ffi_artifact_directory = artifact_directory.join("ffi");
    fs::create_dir_all(&ffi_artifact_directory).whatever_context(
        "Failed to create ffi/ subdirectory under artifacts directory",
    )?;
    let verilator_artifact_directory = artifact_directory.join("obj_dir");
    let dpi_artifact_directory = artifact_directory.join("dpi");
    fs::create_dir_all(&dpi_artifact_directory).whatever_context(
        "Failed to create dpi/ subdirectory under artifacts directory",
    )?;
    // rSVsim: every rebuild gets a new file name (`rsvsim_V<top>_<n>` with
    // this OS's extension; Marlin always used one `.so` name), recorded in
    // `rsvsim-lib.txt`. Libraries are loaded with RTLD_NODELETE (see
    // `load_library`), so reusing a name would keep running the old code in
    // a process that rebuilds a model.
    let current_file = verilator_artifact_directory.join("rsvsim-lib.txt");
    let current = fs::read_to_string(&current_file)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let shared_library_path = verilator_artifact_directory
        .join(current.as_deref().unwrap_or("missing-library"));
    let json_path = verilator_artifact_directory
        .join(format!("V{top_module_mangled}.json"));

    let (dpi_file, dpi_rebuilt) = bind_dpi_if_needed(
        top_module_mangled,
        dpi_functions,
        &dpi_artifact_directory,
    )
    .whatever_context("Failed to build DPI functions")?;

    if !options.force_verilator_rebuild
        && !dpi_rebuilt
        && !needs_verilator_rebuild(
            source_files,
            &shared_library_path,
            &json_path,
        )
        .whatever_context("Failed to check if artifacts need rebuilding")?
    {
        return Ok((shared_library_path, false));
    }

    on_rebuild()?;

    let ffi_wrappers = build_ffi(
        &ffi_artifact_directory,
        top_module_mangled,
        ports,
        config.enable_tracing,
        verilator_version,
    )
    .whatever_context("Failed to build FFI wrappers")?;

    let mut verilator_args: Vec<String> = vec!["-sv".into()];
    for include_directory in include_directories {
        verilator_args.push(format!("-I{include_directory}"));
    }
    if config.verilator_optimization != 0 {
        let level = config.verilator_optimization;
        if (1..=3).contains(&level) {
            verilator_args.push(format!("-O{level}"));
        } else {
            whatever!("Invalid Verilator optimization level: {}", level);
        }
    }
    for ignored_warning in &config.ignored_warnings {
        verilator_args.push(format!("-Wno-{ignored_warning}"));
    }
    if let Some(waveform) = config.enable_tracing {
        verilator_args.push(match waveform {
            Waveform::Vcd if verilator_version < verilator_version!(5 036) => {
                "--trace".into()
            }
            Waveform::Vcd => "--trace-vcd".into(),
            Waveform::Fst => "--trace-fst".into(),
        });
    }

    // Through -CFLAGS/-LDFLAGS they land in the --make json file, which the
    // driver adds after its own flags (so this -std wins).
    let mut cflags: Vec<String> = Vec::new();
    if let Some(cxx_standard) = config.cxx_standard {
        cflags.push(
            match cxx_standard {
                CxxStandard::Cxx98 => "-std=c++98",
                CxxStandard::Cxx11 => "-std=c++11",
                CxxStandard::Cxx14 => "-std=c++14",
                CxxStandard::Cxx17 => "-std=c++17",
                CxxStandard::Cxx20 => "-std=c++20",
                CxxStandard::Cxx23 => "-std=c++23",
                CxxStandard::Cxx26 => "-std=c++26",
            }
            .into(),
        );
    }
    // https://github.com/verilator/verilator/blob/master/docs/guide/faq.rst#why-do-i-get-undefined-reference-to-sc_time_stamp
    cflags.push("-DVL_TIME_CONTEXT".into());
    for additional_include in &config.additional_includes {
        cflags.push(format!("-I{additional_include}"));
    }
    for flag in cflags {
        verilator_args.extend(["-CFLAGS".into(), flag]);
    }
    for additional_library_path in &config.additional_library_paths {
        verilator_args.extend([
            "-LDFLAGS".into(),
            format!("-L{additional_library_path}"),
        ]);
    }

    // The default `cxx_executable` ("c++") means: `tools.cxx` from
    // .rsvsimrc, else detection; anything else is used as given.
    let rc = rc_config()?;
    let explicit_cxx =
        Some(config.cxx_executable.as_str()).filter(|c| *c != "c++");
    let mut notes = Vec::new();
    let compiler = match select::compiler(&rc, explicit_cxx, &mut notes) {
        Ok(c) => c,
        Err(e) => {
            whatever!("{e}");
        }
    };

    let mut extra_cxx: Vec<PathBuf> = vec![ffi_wrappers.into_std_path_buf()];
    if let Some(dpi_file) = dpi_file {
        extra_cxx.push(dpi_file.into_std_path_buf());
    }
    let generation = current
        .as_deref()
        .and_then(|c| c.rsplit_once('_'))
        .and_then(|(_, rest)| rest.split('.').next()?.parse::<u64>().ok())
        .map_or(1, |n| n + 1);
    let new_name = driver::shared_lib_name(&format!(
        "rsvsim_V{top_module_mangled}_{generation}"
    ));
    let new_library_path = verilator_artifact_directory.join(&new_name);
    let request = BuildRequest {
        verilator: verilator.clone(),
        compiler,
        sources: source_files
            .iter()
            .map(|s| s.as_std_path().to_path_buf())
            .collect(),
        top: Some(top_module.to_string()),
        verilator_args,
        mdir: verilator_artifact_directory.as_std_path().to_path_buf(),
        output: Output::SharedLib(new_library_path.as_std_path().to_path_buf()),
        main: false,
        timing: false,
        extra_cxx,
        jobs: 0,
        cache: rsvsim_toolchain::os::cache_dir(),
    };
    if let Err(e) = driver::build(&request, &|_| {}) {
        whatever!("Failed to build the Verilated model: {e}");
    }
    fs::write(&current_file, format!("{new_name}\n"))
        .whatever_context(format!("Failed to write {current_file}"))?;
    // Remove older generations. Unix allows removing a file that is still
    // loaded; on Windows a loaded DLL can't be removed, so it is left for a
    // later build to remove.
    if let Ok(entries) = fs::read_dir(&verilator_artifact_directory) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let base = name.strip_prefix("lib").unwrap_or(&name);
            if base.starts_with("rsvsim_V") && name != new_name {
                let _ = fs::remove_file(e.path());
            }
        }
    }

    Ok((new_library_path, true))
}
