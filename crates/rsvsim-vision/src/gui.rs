//! `rsvsim-gui`: opens the `rsvsim-vision` window without a console window,
//! for a double click in Explorer or a waveform file dropped on it. It starts
//! `rsvsim-vision` from its own folder with the same arguments. Shipped in the
//! Windows archive; macOS has rsvsim-vision.app.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::{Command, ExitCode};

fn start() -> std::io::Result<bool> {
    let mut vision = Command::new(std::env::current_exe()?.with_file_name(
        format!("rsvsim-vision{}", std::env::consts::EXE_SUFFIX),
    ));
    vision
        .args(std::env::args_os().skip(1))
        // show errors in a message box
        .env("RSVSIM_GUI", "1");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        vision.creation_flags(CREATE_NO_WINDOW);
    }
    Ok(vision.status()?.success())
}

fn main() -> ExitCode {
    match start() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("rSVsim")
                .set_description(format!("Can't start rsvsim-vision: {e}"))
                .show();
            ExitCode::FAILURE
        }
    }
}
