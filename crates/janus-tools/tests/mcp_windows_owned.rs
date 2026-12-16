//! Owned test-process entry for the Windows live adapter. Normal Cargo test
//! runs this artifact under its test name and it exits without contacting any
//! process. The desktop fixture alone copies it to the installed sibling name.
#![cfg_attr(not(windows), allow(dead_code))]

#[cfg(windows)]
#[allow(dead_code, unused_imports)] // Imported source contains unit-test modules.
#[path = "../src/bin/janus-mcp.rs"]
mod adapter;

fn main() -> std::process::ExitCode {
    #[cfg(windows)]
    if std::env::args_os().count() == 1
        && std::env::current_exe()
            .ok()
            .as_deref()
            .and_then(std::path::Path::file_name)
            == Some(std::ffi::OsStr::new("janus-mcp.exe"))
    {
        return adapter::owned_fixture_stdio();
    }
    std::process::ExitCode::SUCCESS
}
