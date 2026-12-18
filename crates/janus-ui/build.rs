use base64::{Engine, engine::general_purpose::STANDARD};
use std::{env, fs, path::PathBuf, process::Command};

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let value = text.trim_end_matches(['\r', '\n']);
    (!value.is_empty()).then(|| value.to_owned())
}

fn git_path(name: &str) -> Option<PathBuf> {
    // Git resolves linked-worktree HEAD and shared refs to their actual
    // locations. The build script runs in the crate's manifest directory.
    git(&["rev-parse", "--git-path", name]).map(PathBuf::from)
}

fn watch(path: &std::path::Path) {
    println!("cargo:rerun-if-changed={}", path.display());
}

fn stamp_source_revision() {
    if let Some(revision) = source_revision() {
        println!("cargo:rustc-env=JANUS_BUILD_REVISION={revision}");
    } else {
        // Don't inherit an unrelated revision from the build environment.
        println!("cargo:rustc-env=JANUS_BUILD_REVISION=");
    }
}

fn source_revision() -> Option<String> {
    // Be explicit so non-Windows builds don't fall back to scanning the crate.
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=GIT_DIR");
    println!("cargo:rerun-if-env-changed=GIT_COMMON_DIR");
    // An archive may be extracted inside an unrelated repository.
    let workspace = fs::canonicalize("../..").ok()?;
    let root = fs::canonicalize(git(&["rev-parse", "--show-toplevel"])?).ok()?;
    if workspace != root {
        return None;
    }
    let head = git_path("HEAD").filter(|path| path.is_file())?;
    watch(&head);

    for name in ["packed-refs", "reftable/tables.list"] {
        if let Some(path) = git_path(name).filter(|path| path.is_file()) {
            watch(&path);
        }
    }
    if let Some(reference) =
        git(&["symbolic-ref", "--quiet", "HEAD"]).and_then(|name| git_path(&name))
    {
        if reference.is_file() {
            watch(&reference);
        } else if let Some(parent) = reference.ancestors().skip(1).find(|path| path.is_dir()) {
            // A packed or unborn ref can first appear as a loose ref. Watching
            // the missing file itself would rerun the build on every invocation.
            watch(parent);
        }
    }

    git(&["rev-parse", "--verify", "HEAD^{commit}"])
        .filter(|hash| hash.len() >= 7 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .map(|hash| hash[..7].to_owned())
}

// These are Cargo-generated [[package]] records, not arbitrary TOML.
// Omit missing or ambiguous entries rather than displaying a guessed version.
fn locked_version<'a>(lock: &'a str, name: &str) -> Option<&'a str> {
    let mut matches = lock.split("[[package]]").skip(1).filter_map(|record| {
        let field = |prefix| {
            record
                .lines()
                .find_map(|line| line.strip_prefix(prefix)?.strip_suffix('"'))
        };
        (field("name = \"")? == name).then_some(field("version = \"")?)
    });
    let value = matches.next()?;
    (matches.next().is_none() && printable_version(value)).then_some(value)
}

fn printable_version(value: &str) -> bool {
    value.len() <= 96
        && value
            .trim_start_matches('v')
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_digit)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-+".contains(&byte))
}

fn stamp_components() {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let path = workspace.join("Cargo.lock");
    watch(&path);
    let lock = fs::read_to_string(path).unwrap_or_default();
    for (package, key) in [
        ("gpui-kit", "JANUS_COMPONENT_GPUI_KIT"),
        ("gpui", "JANUS_COMPONENT_GPUI"),
        ("tokio", "JANUS_COMPONENT_TOKIO"),
    ] {
        let version = locked_version(&lock, package).unwrap_or_default();
        println!("cargo:rustc-env={key}={version}");
    }
    let path = workspace.join("assets/icons/tabler/manifest.json");
    watch(&path);
    let icons = fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
    let tag = icons
        .as_ref()
        .and_then(|manifest| manifest.get("tag")?.as_str())
        .filter(|value| printable_version(value))
        .unwrap_or_default();
    println!("cargo:rustc-env=JANUS_COMPONENT_TABLER={tag}");
}

fn stamp_update_key() {
    const INPUT: &str = "JANUS_UPDATE_MINISIGN_PUBLIC_KEY";
    const REQUIRED: &str = "JANUS_REQUIRE_SIGNED_UPDATES";
    println!("cargo:rerun-if-env-changed={INPUT}");
    println!("cargo:rerun-if-env-changed={REQUIRED}");
    let required = match env::var(REQUIRED).as_deref() {
        Ok("true") => true,
        Ok("false") | Err(env::VarError::NotPresent) => false,
        _ => panic!("{REQUIRED} must be true or false"),
    };
    let key = match env::var(INPUT) {
        Ok(value) => value,
        Err(env::VarError::NotPresent) => String::new(),
        Err(_) => panic!("{INPUT} must be one base64 line"),
    };
    if key.is_empty() {
        assert!(!required, "Signed update builds need {INPUT}");
    } else {
        // Only a single Ed25519 Minisign public-key record is accepted here.
        assert!(
            key.len() == 56
                && STANDARD
                    .decode(&key)
                    .is_ok_and(|decoded| decoded.len() == 42 && decoded.starts_with(b"Ed"))
                && minisign_verify::PublicKey::from_base64(&key).is_ok(),
            "{INPUT} must be a one-line Ed25519 Minisign public key"
        );
    }
    println!("cargo:rustc-env=JANUS_PINNED_UPDATE_KEY={key}");
}

fn main() {
    stamp_source_revision();
    stamp_components();
    stamp_update_key();
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    // Native GPUI event dispatch can reenter layout on this thread; the
    // MSVC default 1 MiB reserve is too small for some terminal interactions.
    // Reserve address space only; keep the linker default initial commit.
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bin=janus-ui=/STACK:8388608");
    }

    println!("cargo:rerun-if-changed=janus.rc");
    println!("cargo:rerun-if-changed=../../assets/icons/app_icon.ico");

    let version = env::var("CARGO_PKG_VERSION").expect("missing Cargo package version");
    let [major, minor, patch] = [
        env::var("CARGO_PKG_VERSION_MAJOR"),
        env::var("CARGO_PKG_VERSION_MINOR"),
        env::var("CARGO_PKG_VERSION_PATCH"),
    ]
    .map(|part| {
        part.expect("missing Cargo version component")
            .parse::<u16>()
            .expect("Windows version components must fit in 16 bits")
    });
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("missing Cargo output directory"));
    fs::write(
        out.join("janus-version.h"),
        format!(
            "#define JANUS_VERSION_NUM {major},{minor},{patch},0\n#define JANUS_VERSION_TEXT \"{version}\"\n"
        ),
    )
    .expect("failed to write Windows version resource header");

    embed_resource::compile(
        "janus.rc",
        embed_resource::ParamsIncludeDirs([out.as_path()]),
    )
    .manifest_required()
    .expect("failed to compile and embed Janus Windows resources");
}
