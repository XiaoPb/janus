//! Exercise the binary Cargo ships, not the console-based Rust test harness.
#![cfg(windows)]

use std::io::{Read, Seek, SeekFrom};
use std::process::Command;

const JANUS: &str = env!("CARGO_BIN_EXE_janus-ui");

#[test]
fn desktop_executable_uses_the_windows_gui_subsystem() -> std::io::Result<()> {
    let mut exe = std::fs::File::open(JANUS)?;
    let mut word = [0; 4];
    exe.seek(SeekFrom::Start(0x3c))?; // DOS e_lfanew
    exe.read_exact(&mut word)?;
    exe.seek(SeekFrom::Start(u32::from_le_bytes(word).into()))?;
    exe.read_exact(&mut word)?;
    assert_eq!(&word, b"PE\0\0");
    // COFF header followed by the same Subsystem offset in PE32 and PE32+.
    exe.seek(SeekFrom::Current(20 + 68))?;
    let mut subsystem = [0; 2];
    exe.read_exact(&mut subsystem)?;
    assert_eq!(u16::from_le_bytes(subsystem), 2, "expected WINDOWS_GUI");
    Ok(())
}

#[test]
fn gui_entry_preserves_redirected_diagnostic_streams() {
    // This combination always fails before opening a window or loading settings.
    let result = Command::new(JANUS)
        .env("JANUS_BACKEND", "mock")
        .args(["--smoke-mock", "--parity=home"])
        .output()
        .expect("launch Janus");
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr).contains("--smoke-mock"));
}
