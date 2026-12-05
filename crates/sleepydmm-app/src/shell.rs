//! Showing files in other programs: Explorer and VS Code.

use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

/// Opens `file` at `line` in VS Code (`code -g`), which must be on `PATH`.
pub fn open_in_vscode(file: &Path, line: u32) -> Result<(), String> {
    let mut target = file.as_os_str().to_owned();
    target.push(format!(":{line}"));
    // `code` is a batch file; Rust only finds it on PATH under its full name.
    Command::new("code.cmd")
        .arg("-g")
        .arg(target)
        .spawn()
        .map(drop)
        .map_err(|e| format!("Couldn't start VS Code (code.cmd on PATH): {e}"))
}

/// Opens an Explorer window on the folder of `file`, with the file selected.
pub fn show_in_explorer(file: &Path) -> Result<(), String> {
    // Explorer takes only backslashes, which making the path absolute gives.
    let file = std::path::absolute(file).map_err(|e| format!("{}: {e}", file.display()))?;
    if !file.is_file() {
        return Err(format!("There is no file {}", file.display()));
    }
    // Explorer reads its command line its own way: the quotes go around the path alone.
    let mut select = std::ffi::OsString::from("/select,\"");
    select.push(&file);
    select.push("\"");
    Command::new("explorer.exe")
        .raw_arg(select)
        .spawn()
        .map(drop)
        .map_err(|e| format!("Couldn't start Explorer: {e}"))
}
