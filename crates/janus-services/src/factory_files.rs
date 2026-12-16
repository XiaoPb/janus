//! Bounded local reads for the synthetic factory rehearsal. No device binding.
use crate::factory::{Fixture, InputError, MAX_INPUT_BYTES, Plan};
use std::{fs::File, io::Read, path::Path};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LoadError {
    UnsupportedFile,
    InvalidInput,
    TooLarge,
    ReadFailed,
}

fn bytes(path: &Path) -> Result<Vec<u8>, LoadError> {
    if !path
        .extension()
        .and_then(|v| v.to_str())
        .is_some_and(|v| v.eq_ignore_ascii_case("json"))
    {
        return Err(LoadError::UnsupportedFile);
    }
    let meta = path.metadata().map_err(|_| LoadError::ReadFailed)?;
    if !meta.is_file() {
        return Err(LoadError::UnsupportedFile);
    }
    if meta.len() > MAX_INPUT_BYTES as u64 {
        return Err(LoadError::TooLarge);
    }
    let file = File::open(path).map_err(|_| LoadError::ReadFailed)?;
    if !file
        .metadata()
        .map_err(|_| LoadError::ReadFailed)?
        .is_file()
    {
        return Err(LoadError::UnsupportedFile);
    }
    let mut data = Vec::new();
    file.take(MAX_INPUT_BYTES as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| LoadError::ReadFailed)?;
    if data.len() > MAX_INPUT_BYTES {
        return Err(LoadError::TooLarge);
    }
    Ok(data)
}

fn invalid(error: InputError) -> LoadError {
    if error == InputError::TooLarge {
        LoadError::TooLarge
    } else {
        LoadError::InvalidInput
    }
}

pub fn plan(path: &Path) -> Result<Plan, LoadError> {
    Plan::parse_json(&bytes(path)?).map_err(invalid)
}

pub fn fixture(path: &Path) -> Result<Fixture, LoadError> {
    Fixture::parse_json(&bytes(path)?).map_err(invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_wrong_suffix_directories_excess_bytes_and_invalid_json() {
        let dir = std::env::temp_dir().join(format!(
            "janus-factory-files-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let wrong = dir.join("plan.txt");
        std::fs::write(&wrong, b"{}").unwrap();
        assert_eq!(plan(&wrong), Err(LoadError::UnsupportedFile));
        let directory = dir.join("folder.json");
        std::fs::create_dir(&directory).unwrap();
        assert_eq!(plan(&directory), Err(LoadError::UnsupportedFile));
        let json = dir.join("example.JSON");
        std::fs::write(&json, vec![b'x'; MAX_INPUT_BYTES + 1]).unwrap();
        assert_eq!(fixture(&json), Err(LoadError::TooLarge));
        std::fs::write(&json, b"{}").unwrap();
        assert_eq!(plan(&json), Err(LoadError::InvalidInput));
        assert_eq!(fixture(&json), Err(LoadError::InvalidInput));
        std::fs::remove_file(wrong).unwrap();
        std::fs::remove_file(json).unwrap();
        std::fs::remove_dir(directory).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
