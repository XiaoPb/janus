//! Builds its own mock cdylib in a uniquely created directory and loads that exact
//! file only. Does NOT load SEGGER DLL or claim a vendor ABI has been validated.
use std::{
    path::PathBuf,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};
#[repr(C)]
struct Start {
    address: u32,
    reserved: [u32; 3],
}
#[repr(C)]
struct Descriptor {
    index: i32,
    direction: u32,
    name: [u8; 32],
    capacity: u32,
    flags: u32,
}
#[repr(C)]
struct Status {
    transferred: u32,
    read: u32,
    overflow: i32,
    running: i32,
    up: i32,
    down: i32,
    reserved: [u32; 2],
}
struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        // Exactly the uniquely created fixture; only remove the file we created.
        let name = format!(
            "{}janus_mock_vendor{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_SUFFIX
        );
        let _ = std::fs::remove_file(self.0.join(name));
        // Windows linker may also emit a small import library/PDB. Enumerate only
        // direct children of this private scratch directory; never recurse.
        if let Ok(entries) = std::fs::read_dir(&self.0) {
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|kind| kind.is_file()) {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        let _ = std::fs::remove_dir(&self.0);
    }
}
#[test]
fn synthetic_layout_and_actual_mock_cdylib_calls_preserve_exact_extents() {
    assert_eq!((size_of::<Start>(), align_of::<Start>()), (16, 4));
    assert_eq!((size_of::<Descriptor>(), align_of::<Descriptor>()), (48, 4));
    assert_eq!((size_of::<Status>(), align_of::<Status>()), (32, 4));
    assert_eq!(std::mem::offset_of!(Descriptor, name), 8);
    assert_eq!(std::mem::offset_of!(Descriptor, capacity), 40);
    assert_eq!(std::mem::offset_of!(Status, reserved), 24);
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let parent = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(&parent).unwrap();
    let scratch = Scratch(parent.join(format!(
        "janus-test-rtt-abi-{}-{unique}",
        std::process::id()
    )));
    std::fs::create_dir(&scratch.0).unwrap_or_else(|e| panic!("create mock ABI scratch: {e}"));
    let mock_source =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rtt_mock_dylib.rs");
    let library = scratch.0.join(format!(
        "{}janus_mock_vendor{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ));
    let output = Command::new(std::env::var_os("RUSTC").unwrap_or("rustc".into()))
        .env("TEMP", &scratch.0)
        .env("TMP", &scratch.0)
        .args([
            "--edition",
            "2024",
            "--crate-type",
            "cdylib",
            "--crate-name",
            "janus_mock_vendor",
        ])
        .arg(&mock_source)
        .arg("-o")
        .arg(&library)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        library.is_absolute()
            && std::fs::symlink_metadata(&library)
                .unwrap()
                .file_type()
                .is_file()
    );
    // The test compiled this library from checked-in, synthetic code immediately above.
    let lib = unsafe { libloading::Library::new(&library) }.unwrap();
    unsafe {
        let sizes = lib
            .get::<unsafe extern "system" fn(*mut u32, usize) -> i32>(b"janus_mock_sizes")
            .unwrap();
        let descriptor = lib
            .get::<unsafe extern "system" fn(i32, u32, *mut u8, usize) -> i32>(
                b"janus_mock_descriptor",
            )
            .unwrap();
        let read = lib
            .get::<unsafe extern "system" fn(*mut u8, u32) -> i32>(b"janus_mock_read")
            .unwrap();
        let write = lib
            .get::<unsafe extern "system" fn(*const u8, u32) -> i32>(b"janus_mock_write")
            .unwrap();
        let bad_count = lib
            .get::<unsafe extern "system" fn(u32) -> i32>(b"janus_mock_invalid_count")
            .unwrap();
        assert!(
            lib.get::<unsafe extern "system" fn()>(b"janus_mock_required_missing")
                .is_err()
        );
        let mut actual = [0; 3];
        assert_eq!(sizes(actual.as_mut_ptr(), 3), 0);
        assert_eq!(actual, [16, 48, 32]);
        assert!(sizes(actual.as_mut_ptr(), 2) < 0);
        let mut d = Descriptor {
            index: 0,
            direction: 0,
            name: [0; 32],
            capacity: 0,
            flags: 0,
        };
        assert!(descriptor(1, 1, (&raw mut d).cast(), 47) < 0);
        assert_eq!(d.capacity, 0);
        assert_eq!(
            descriptor(1, 1, (&raw mut d).cast(), size_of::<Descriptor>()),
            0
        );
        assert_eq!(
            (d.index, d.direction, d.capacity, d.flags),
            (1, 1, 2048, 0x40)
        );
        assert_eq!(&d.name[..5], b"mock\0");
        let mut bytes = [0xCC; 8];
        assert_eq!(read(bytes.as_mut_ptr(), 3), 3);
        assert_eq!(&bytes[..3], &[0, 255, 0x55]);
        assert_eq!(&bytes[3..], &[0xCC; 5]);
        assert_eq!(write(bytes.as_ptr(), 3), 2);
        assert!(write(bytes.as_ptr(), 2) < 0);
        assert_eq!(bad_count(3), 4); // must be rejected at the host admission boundary.
    }
    drop(lib); // Windows library release must precede removal of the fixture.
}
