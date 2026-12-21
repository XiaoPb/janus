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

/// Embed only the license inventory for this release platform and payload.
fn stamp_third_party() {
    const WORKER: &str = "JANUS_WITH_LUA";
    let worker = match env::var(WORKER).as_deref() {
        Ok("true") => true,
        Ok("false") | Err(env::VarError::NotPresent) => false,
        _ => panic!("{WORKER} must be true or false"),
    };
    println!("cargo:rerun-if-env-changed={WORKER}");
    println!("cargo:rustc-env=JANUS_WITH_LUA_BUILD={worker}");
    let path = std::path::Path::new("../../target/third-party/catalog.json");
    watch(path);
    let input: serde_json::Value =
        serde_json::from_slice(&fs::read(path).unwrap_or_else(|error| {
            panic!("Cannot read generated third-party catalog ({}): {error}; run: python scripts/third-party-licenses.py", path.display())
        }))
            .expect("decode third-party catalog");
    let target = env::var("TARGET").expect("Cargo target");
    let includes = |entry: &serde_json::Value, key: &str| {
        entry[key]
            .as_array()
            .expect("catalog platform array")
            .iter()
            .any(|value| value.as_str() == Some(&target))
    };
    let mut texts = serde_json::Map::new();
    let mut libraries = Vec::new();
    for entry in input["libraries"].as_array().expect("catalog entries") {
        if includes(entry, "targets") || (worker && includes(entry, "worker_targets")) {
            for document in entry["documents"].as_array().expect("catalog documents") {
                let key = document[1].as_str().expect("catalog document key");
                let text = input["texts"][key].as_str().expect("catalog document text");
                texts.entry(key.to_owned()).or_insert_with(|| text.into());
            }
            libraries.push(serde_json::json!({
                "name": entry["name"],
                "version": entry["version"],
                "license": entry["license"],
                "declared": entry["declared"],
                "documents": entry["documents"],
            }));
        }
    }
    assert!(
        !libraries.is_empty(),
        "No third-party license records for {target}; verify the target and run: python scripts/third-party-licenses.py"
    );
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
    fs::write(
        out.join("third-party.json"),
        serde_json::to_vec(&serde_json::json!({"libraries": libraries, "texts": texts}))
            .expect("encode third-party catalog"),
    )
    .expect("write third-party catalog");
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
    stamp_third_party();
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
