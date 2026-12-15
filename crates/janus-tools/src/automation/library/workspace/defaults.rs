use super::*;

const ASSETS: &[(&str, &[u8])] = &[
    (
        "timer/default-timers.json",
        include_bytes!("../../../../assets/automation/default-timers.json"),
    ),
    (
        "commands/commands.json",
        include_bytes!("../../../../assets/automation/commands.json"),
    ),
    (
        "rules/reply-rules.json",
        include_bytes!("../../../../assets/automation/reply-rules.json"),
    ),
    (
        "lua/preview-ping.lua",
        include_bytes!("../../../../assets/automation/preview-ping.lua"),
    ),
    (
        "lua/preview-parameters.lua",
        include_bytes!("../../../../assets/automation/preview-parameters.lua"),
    ),
    (
        "lua/preview-binary.lua",
        include_bytes!("../../../../assets/automation/preview-binary.lua"),
    ),
];

fn path_taken(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

impl Library {
    /// Install ordinary selectable samples once per applied root. Never bind, run or overwrite.
    /// Call after loading/migrating the user's managed workspace.
    pub fn install_workspace_defaults(root: &Path) -> Result<(), String> {
        let workspace = Workspace::new(root)?;
        let marker = workspace.dir.join(".defaults-v1");
        if exists_managed(&marker)? {
            return Ok(());
        }
        for &(relative, body) in ASSETS {
            let target = workspace.dir.join(relative);
            if !path_taken(&target)?
                && let Err(error) = write_atomic(&target, body, false)
                && !path_taken(&target)?
            {
                return Err(error);
            }
        }
        if let Err(error) = write_atomic(&marker, b"1\n", false)
            && !exists_managed(&marker)?
        {
            return Err(error);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_assets_are_selectable_unbound_and_not_reinstalled() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        Library::install_workspace_defaults(root).unwrap();
        for (mode, count) in [
            (WorkspaceMode::Timer, 1),
            (WorkspaceMode::Commands, 1),
            (WorkspaceMode::Rules, 1),
            (WorkspaceMode::Lua, 3),
        ] {
            let catalog = Library::catalog_workspace(root, mode).unwrap();
            assert_eq!(catalog.len(), count, "{mode:?}");
            for file in catalog {
                let lib = Library::load_workspace_file(root, mode, &file).unwrap();
                assert!(lib.timers.iter().all(|t| t.binding.is_none()));
                assert!(lib.commands.iter().all(|c| c.binding.is_none()));
                assert!(lib.rules.iter().all(|r| !r.enabled && r.binding.is_none()));
                assert!(lib.scripts.iter().all(|s| s.binding.is_none()));
            }
        }
        let timer = root.join("scripts/timer/default-timers.json");
        fs::remove_file(&timer).unwrap();
        Library::install_workspace_defaults(root).unwrap();
        assert!(!timer.exists());
    }

    #[test]
    fn user_conflicts_and_managed_workspace_are_never_overwritten() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        Library::default().save_workspace(root).unwrap();
        let target = root.join("scripts/commands/commands.json");
        fs::write(&target, b"user content").unwrap();
        Library::install_workspace_defaults(root).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"user content");
        assert_eq!(
            Library::load_workspace(root, None).unwrap(),
            Library::default()
        );
    }
}
