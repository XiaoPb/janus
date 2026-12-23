#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

fn main() {
    #[cfg(all(
        any(windows, target_os = "linux", target_os = "macos"),
        feature = "rtt-vendor-native"
    ))]
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new("--janus-rtt-vendor-worker"))
    {
        let result = janus_services::rtt::vendor_worker_entry();
        std::process::exit(if result.is_ok() { 0 } else { 1 });
    }
    janus_ui::run();
}
