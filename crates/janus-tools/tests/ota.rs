use janus_tools::ota::{OtaError, Protocol::*, inspect, simulate};
use std::{
    fs,
    io::{Cursor, Write},
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};
use zip::{ZipWriter, write::SimpleFileOptions};
struct Fixture(PathBuf);
impl Fixture {
    fn new(ext: &str, bytes: &[u8]) -> Self {
        static INDEX: AtomicUsize = AtomicUsize::new(0);
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "janus-ota-{}-{}.{ext}",
            std::process::id(),
            INDEX.fetch_add(1, Ordering::Relaxed)
        ));
        fs::File::create_new(&path)
            .unwrap()
            .write_all(bytes)
            .unwrap();
        Self(path)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
fn zip(files: &[(&str, &[u8])]) -> Fixture {
    let mut w = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in files {
        w.start_file(*name, SimpleFileOptions::default()).unwrap();
        w.write_all(data).unwrap();
    }
    Fixture::new("zip", &w.finish().unwrap().into_inner())
}
fn smp() -> Vec<u8> {
    let mut bytes = vec![0; 131072];
    bytes[..4].copy_from_slice(&[61, 184, 243, 150]);
    bytes[8] = 32;
    bytes[12..16].copy_from_slice(&131040u32.to_le_bytes());
    bytes[20] = 2;
    bytes
}
fn goodix() -> Vec<u8> {
    let mut data = vec![0; 2049];
    data.extend(b"DG");
    data.extend(31u16.to_le_bytes());
    data.extend(2049u32.to_le_bytes());
    data.extend([0; 40]);
    data
}
#[test]
fn ota_public_entry_drives_wire_upload_after_source_replacement() {
    let image = smp();
    let manifest=br#"{"format-version":1,"files":[{"type":"application","file":"app.bin","board":"devboard","version_MCUBOOT":"2.0.0","size":131072}]}"#;
    let file = zip(&[("manifest.json", manifest), ("app.bin", &image)]);
    let package = inspect(Smp, &file.0).unwrap();
    assert_eq!(package.info().target.as_deref(), Some("devboard"));
    assert_eq!(package.info().version.as_deref(), Some("2.0.0"));
    assert_eq!(package.info().sha256.len(), 64);
    fs::write(&file.0, b"changed").unwrap();
    assert!(inspect(Smp, &file.0).is_err());
    let mut last = 0;
    simulate(&package, &AtomicBool::new(false), |p| {
        assert!(p.sent > last && p.sent <= p.total);
        last = p.sent
    })
    .unwrap();
    assert_eq!(last, image.len());
}
#[test]
fn ota_goodix_bin_and_zip_identical_no_reset() {
    let data = goodix();
    let file = Fixture::new("bin", &data);
    let zipped = zip(&[
        ("fw.bin", &data),
        ("manifest.json", br#"{"unrelated":true}"#),
    ]);
    let package = inspect(GoodixNormal, &file.0).unwrap();
    assert_eq!(package.info().version.as_deref(), Some("31"));
    assert_eq!(
        inspect(GoodixNormal, &zipped.0).unwrap().info().sha256,
        package.info().sha256
    );
    let mut sent = vec![];
    simulate(&package, &AtomicBool::new(false), |p| sent.push(p.sent)).unwrap();
    assert_eq!(sent, [1024, 2048, data.len()]);
    assert!(inspect(Smp, &file.0).is_err());
    assert!(inspect(Smp, &zipped.0).is_err());
}
#[test]
fn ota_rejects_ambiguous_paths_bombs_and_bad_digests() {
    let data = smp();
    for (f, e) in [
        (zip(&[("../app.bin", &data)]), OtaError::InvalidPackage),
        (
            zip(&[("app.bin", &data), ("APP.bin", &data)]),
            OtaError::Ambiguous,
        ),
        (
            zip(&[("app.bin", &data), ("extra.bin", &data)]),
            OtaError::Ambiguous,
        ),
        (
            zip(&[("manifest.json", &vec![0; 65537])]),
            OtaError::TooLarge,
        ),
        (
            zip(&[
                ("app.bin", &data),
                (
                    "manifest.json",
                    br#"{"files":[{"type":"application","file":"app.bin","sha256":"bad"}]}"#,
                ),
            ]),
            OtaError::Integrity,
        ),
    ] {
        assert_eq!(inspect(Smp, &f.0).unwrap_err(), e);
    }
}
#[test]
fn ota_distinguishes_application_from_secondary_image() {
    let data = smp();
    let manifest=br#"{"files":[{"type":"application","file":"app.bin"},{"type":"bootloader","file":"bootloader.bin"}]}"#;
    let f = zip(&[
        ("bootloader.bin", b"not-an-application"),
        ("manifest.json", manifest),
        ("APP.bin", &data),
    ]);
    let pkg = inspect(Smp, &f.0).unwrap();
    assert_eq!(pkg.info().name, "APP.bin");
    let conflicting =br#"{"files":[{"type":"application","file":"app.bin"},{"type":"application","file":"other.bin"}]}"#;
    let f = zip(&[
        ("manifest.json", conflicting),
        ("app.bin", &data),
        ("other.bin", &data),
    ]);
    assert_eq!(inspect(Smp, &f.0).unwrap_err(), OtaError::Ambiguous);
}
#[test]
fn ota_version_suffix_allowed_only_for_zero_build() {
    let mut bytes = smp();
    for (build, version, ok) in [
        (0u32, "2.0.0+0", true),
        (4, "2.0.0+4", true),
        (4, "2.0.0+4+0", false),
    ] {
        bytes[24..28].copy_from_slice(&build.to_le_bytes());
        let manifest=serde_json::json!({"files":[{"type":"application","file":"app.bin","version_MCUBOOT":version}]}).to_string();
        let f = zip(&[("manifest.json", manifest.as_bytes()), ("app.bin", &bytes)]);
        assert_eq!(inspect(Smp, &f.0).is_ok(), ok);
    }
}
