#![windows_subsystem = "windows"]
use std::{env, io, process::Command, os::windows::process::CommandExt};

#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(window: usize, text: *const u16, title: *const u16, flags: u32) -> i32;
}

fn launch() -> io::Result<()> {
    let exe = env::current_exe()?;
    let root = exe.parent().ok_or(io::ErrorKind::NotFound)?;
    let script = root.join("app.py");
    if !script.is_file() || !root.join("runtime/pythonw.exe").is_file() {
        return Err(io::Error::new(io::ErrorKind::NotFound,
            "Extract the entire ZIP into one folder before opening Sl-Envy.exe."));
    }
    let status = Command::new(root.join("runtime/pythonw.exe"))
        .arg(script).args(env::args_os().skip(1)).current_dir(root)
        .creation_flags(0x08000000).status()?;
    if !status.success() {
        return Err(io::Error::other(format!("The editor exited with {status}. See LyricsSRT/app.log in your user folder.")));
    }
    Ok(())
}

fn main() {
    if let Err(err) = launch() {
        let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
        unsafe { MessageBoxW(0, wide(&err.to_string()).as_ptr(), wide("Sl-Envy").as_ptr(), 0x10); }
    }
}
