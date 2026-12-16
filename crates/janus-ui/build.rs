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

fn main() {
    stamp_source_revision();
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
