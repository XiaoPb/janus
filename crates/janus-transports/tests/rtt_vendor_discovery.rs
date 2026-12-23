//! Read-only file observations only; no vendor DLL is ever loaded or called.
#[path = "../src/rtt_vendor_discovery.rs"]
mod discovery;
use discovery::{Architecture, PeInfo, inspect_pe};
use std::io::Cursor;
fn fake(machine: u16, magic: u16, signed: bool) -> Vec<u8> {
    let mut b = vec![0u8; 1024];
    b[..2].copy_from_slice(b"MZ");
    b[60..64].copy_from_slice(&128u32.to_le_bytes());
    b[128..132].copy_from_slice(b"PE\0\0");
    b[132..134].copy_from_slice(&machine.to_le_bytes());
    b[148..150].copy_from_slice(&240u16.to_le_bytes());
    b[150..152].copy_from_slice(&0x2000u16.to_le_bytes());
    let opt = 152;
    b[opt..opt + 2].copy_from_slice(&magic.to_le_bytes());
    let dirs = if magic == 0x10b { 92 } else { 108 };
    b[opt + dirs..opt + dirs + 4].copy_from_slice(&16u32.to_le_bytes());
    if signed {
        let pos = opt + dirs + 4 + 32;
        b[pos..pos + 4].copy_from_slice(&512u32.to_le_bytes());
        b[pos + 4..pos + 8].copy_from_slice(&16u32.to_le_bytes());
        b[512..516].copy_from_slice(&16u32.to_le_bytes());
        b[516..518].copy_from_slice(&0x200u16.to_le_bytes());
        b[518..520].copy_from_slice(&2u16.to_le_bytes());
    }
    b
}
#[test]
fn pe_arch_and_certificate_presence_not_trust() {
    for (machine, magic, arch) in [
        (0x8664, 0x20b, Architecture::X64),
        (0x14c, 0x10b, Architecture::X86),
        (0xaa64, 0x20b, Architecture::Arm64),
    ] {
        for signed in [true, false] {
            assert_eq!(
                inspect_pe(Cursor::new(fake(machine, magic, signed))).unwrap(),
                PeInfo {
                    arch,
                    embedded_certificate: signed
                }
            );
        }
    }
}
#[test]
fn malformed_or_wrong_pe_metadata_rejected() {
    let valid = fake(0x8664, 0x20b, true);
    for (at, value) in [
        (0, 0),
        (60, 0),
        (132, 0),
        (152, 0),
        (151, 0),
        (152 + 144, 1),
        (518, 0),
    ] {
        let mut bytes = valid.clone();
        bytes[at] = value;
        assert!(inspect_pe(Cursor::new(bytes)).is_err(), "{at}");
    }
    assert!(inspect_pe(Cursor::new(&valid[..510])).is_err());
    assert!(inspect_pe(Cursor::new(fake(0x8664, 0x10b, false))).is_err());
}
#[cfg(windows)]
#[test]
fn paths_are_not_walked_over_network_or_relative() {
    use discovery::windows_observation::discover;
    for path in [
        r"\\remote\share\SEGGER",
        r"\\?\UNC\remote\share\SEGGER",
        r"relative\SEGGER",
        r"C:SEGGER",
        r"C:\Program Files\..\SEGGER",
    ] {
        assert!(discover(std::path::Path::new(path)).is_err(), "{path}");
    }
}
#[cfg(windows)]
#[test]
#[ignore = "read-only local installed J-Link observation; no probe access"]
fn inspect_installed_jlink_candidates_readonly() {
    use discovery::windows_observation::discover;
    let root = std::env::var_os("JANUS_TEST_JLINK_INSTALLED_ROOT")
        .expect("explicit local installation root");
    let found = discover(std::path::Path::new(&root)).unwrap();
    for c in &found {
        println!(
            "candidate {} {:?} {} B certificate={} cached_policy={:08X} close={:08X} signer={:?} sha256={}",
            c.release_dir,
            c.info.arch,
            c.length,
            c.info.embedded_certificate,
            c.cached_signature.policy_code,
            c.cached_signature.state_close_code,
            c.cached_signature.observed_signer,
            c.sha256
        );
        assert_eq!(c.path.file_name().unwrap(), "JLink_x64.dll");
        assert_eq!(c.info.arch, Architecture::X64);
    }
    assert!(!found.is_empty(), "no candidate observed");
}

#[cfg(windows)]
#[test]
fn invalid_profile_cannot_probe_an_installation_or_admit_a_publisher() {
    use discovery::windows_observation::prepare_vendor_candidate;
    for (digest, cert) in [
        ("", ""),
        ("not a digest", "not a cert"),
        ("abc", "abc"),
        ("SEGGER", "SEGGER"),
    ] {
        let result = prepare_vendor_candidate(digest, cert);
        assert!(result.is_err());
        assert_eq!(
            result.err().unwrap().kind(),
            std::io::ErrorKind::PermissionDenied
        );
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
#[ignore = "explicit read-only installed reviewed V9.80 profile preparation; no DLL load or probe access"]
fn prepare_installed_reviewed_vendor_profile_readonly() {
    use discovery::windows_observation::{DiscoverySource, prepare_vendor_profile};
    assert_eq!(
        std::env::var("JANUS_TEST_JLINK_REVIEWED_VERSION").unwrap(),
        "9.80.0.0"
    );
    let signer = std::env::var("JANUS_TEST_JLINK_REVIEWED_SIGNER_SHA256").unwrap();
    assert!(
        signer.eq_ignore_ascii_case(
            "267B45BE3CCBAF1CA9F4D2499CBB65F6C58CF5D70503E1AEAA229E83EA306E01"
        )
    );
    let candidate = prepare_vendor_profile([9, 80, 0, 0], &signer).unwrap();
    assert_eq!(candidate.version(), Some([9, 80, 0, 0]));
    assert_ne!(candidate.identity_key(), [0; 24]);
    // Explicitly selected actual installed profile can come from registry or known folder.
    if std::env::var_os("JANUS_TEST_JLINK_EXPECT_REGISTRY_OFFICIAL").is_some() {
        assert_eq!(candidate.source(), DiscoverySource::RegistryOfficial);
    }
    assert_eq!(candidate.path().file_name().unwrap(), "JLink_x64.dll");
    assert_eq!(candidate.sha256().len(), 64);
    assert!(candidate.sha256().bytes().all(|b| b.is_ascii_hexdigit()));
    candidate.revalidate().unwrap();
    println!(
        "reviewed V9.80.0.0 candidate pinned and revalidated; sha256={}",
        candidate.sha256()
    );
}
