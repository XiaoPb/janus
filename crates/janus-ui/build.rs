use std::{env, fs, path::PathBuf};

fn main() {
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
