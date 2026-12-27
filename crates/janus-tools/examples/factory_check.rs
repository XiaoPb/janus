//! Inspect a configuration, optionally evaluate a completed offline MCU replay.
use janus_tools::factory::{
    MAX_INPUT_BYTES,
    profile::{Chip, Profile},
};
use std::{
    env,
    fs::File,
    io::{self, Read},
};
fn read(source: impl Read) -> Result<Vec<u8>, String> {
    let mut bytes = vec![];
    source
        .take(MAX_INPUT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_INPUT_BYTES {
        return Err("input exceeds 128 KiB".into());
    }
    Ok(bytes)
}
fn main() -> Result<(), String> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let usage = "factory_check gh3036|gh3220 CONFIG.yaml [--register-dir DIR|--rpc-replay DIR|--replay|--replay-csv|--samples ITEM RX.bin]";
    let chip = match args.first().and_then(|s| s.to_str()) {
        Some("gh3036") => Chip::Gh3036,
        Some("gh3220") => Chip::Gh3220,
        _ => return Err(usage.into()),
    };
    let file = File::open(args.get(1).ok_or(usage)?).map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("not a file".into());
    }
    let profile = Profile::parse(&read(file)?, chip)?;
    let report = match &args[2..] {
        [flag, dir] if flag == "--rpc-replay" => janus_tools::factory::registers::evaluate_rpc(
            &profile,
            std::path::Path::new(dir),
            &read(io::stdin())?,
        )?,
        [flag, item, path] if flag == "--samples" => {
            use janus_tools::factory::{Item, compute::analyze_rx};
            let item = match item.to_str() {
                Some("base_noise") => Item::BaseNoise,
                Some("ppg_noise") => Item::PpgNoise,
                Some("lpctr") => Item::Lpctr,
                Some("lplctr") => Item::Lplctr,
                _ => return Err(usage.into()),
            };
            let rx = File::open(path).map_err(|e| e.to_string())?;
            if !rx.metadata().is_ok_and(|m| m.is_file()) {
                return Err("expected RX file".into());
            }
            let analysis = analyze_rx(&profile, item, rx)?;
            serde_json::json!({"source":"offline","chip":chip,"config_sha256":profile.sha256,"analysis":analysis})
        }
        [flag, dir] if flag == "--register-dir" => {
            let tables =
                janus_tools::factory::registers::load(&profile, std::path::Path::new(dir))?;
            serde_json::json!({"source":"configuration","chip":chip,"pathway":profile.pathway,"tables":tables})
        }
        [flag] if flag == "--replay-csv" => {
            use std::io::Write;
            let csv = profile.replay_csv(&read(io::stdin())?)?;
            return io::stdout()
                .write_all(csv.as_bytes())
                .map_err(|e| e.to_string());
        }
        [] => serde_json::json!({"source":"configuration","profile":profile,
        "fg_over_limit":profile.steps.iter().filter(|s|chip==Chip::Gh3036 && s.thresholds.len()>20).map(|s|s.item).collect::<Vec<_>>()}),
        [flag] if flag == "--replay" => profile.evaluate_replay(&read(io::stdin())?)?,
        _ => return Err(usage.into()),
    };
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    Ok(())
}
