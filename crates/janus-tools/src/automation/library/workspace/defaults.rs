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

const LUA_EXAMPLES: &[(&str, &[u8])] = &[
    (
        "lua/preview-encoding.lua",
        include_bytes!("../../../../assets/automation/preview-encoding.lua"),
    ),
    (
        "lua/device-wait-any.lua",
        include_bytes!("../../../../assets/automation/device-wait-any.lua"),
    ),
    (
        "lua/device-protocol-frame.lua",
        include_bytes!("../../../../assets/automation/device-protocol-frame.lua"),
    ),
    (
        "lua/device-tcp-accept.lua",
        include_bytes!("../../../../assets/automation/device-tcp-accept.lua"),
    ),
];

macro_rules! at_assets {
    ($($stem:literal),+ $(,)?) => {
        &[
            $(
                (concat!("commands/", $stem, "-commands.json"), include_bytes!(concat!("../../../../assets/automation/", $stem, "-commands.json"))),
                (concat!("rules/", $stem, "-rules.json"), include_bytes!(concat!("../../../../assets/automation/", $stem, "-rules.json"))),
            )+
        ]
    };
}
const AT_ASSETS: &[(&str, &[u8])] = at_assets!(
    "at-esp8266-esp-at-v2.2.0.0",
    "at-esp32-esp-at-v4.1.0.0",
    "at-sim800-v1.12",
    "at-sim7600-v3.00",
    "at-quectel-ec25-v1.3",
    "at-quectel-bg96-v2.3",
);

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
        install(&workspace, ".defaults-v1", ASSETS)?;
        install(&workspace, ".at-defaults-v1", AT_ASSETS)?;
        install(&workspace, ".lua-examples-v1", LUA_EXAMPLES)
    }
}

fn install(workspace: &Workspace, marker: &str, assets: &[(&str, &[u8])]) -> Result<(), String> {
    let marker = workspace.dir.join(marker);
    if exists_managed(&marker)? {
        return Ok(());
    }
    for &(relative, body) in assets {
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
            (WorkspaceMode::Commands, 7),
            (WorkspaceMode::Rules, 7),
            (WorkspaceMode::Lua, 7),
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
    fn existing_root_gets_at_upgrade_without_recreating_generic_defaults() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let workspace = Workspace::new(root).unwrap();
        install(&workspace, ".defaults-v1", ASSETS).unwrap();
        let removed_generic = workspace.dir.join("rules/reply-rules.json");
        fs::remove_file(&removed_generic).unwrap();

        Library::install_workspace_defaults(root).unwrap();
        assert!(!removed_generic.exists());
        let command_files = Library::catalog_workspace(root, WorkspaceMode::Commands).unwrap();
        let rule_files = Library::catalog_workspace(root, WorkspaceMode::Rules).unwrap();
        assert_eq!(command_files.len(), 7);
        assert_eq!(rule_files.len(), 6);
        for &(path, bytes) in AT_ASSETS {
            let (dir, name) = path.split_once('/').unwrap();
            assert_eq!(fs::read(workspace.dir.join(path)).unwrap(), bytes);
            let (mode, files, other) = if dir == "commands" {
                (WorkspaceMode::Commands, &command_files, &rule_files)
            } else {
                (WorkspaceMode::Rules, &rule_files, &command_files)
            };
            assert!(!other.iter().any(|entry| entry.name == name));
            let entry = files.iter().find(|entry| entry.name == name).unwrap();
            let lib = Library::load_workspace_file(root, mode, entry).unwrap();
            if mode == WorkspaceMode::Rules {
                assert!(
                    !lib.rules.is_empty()
                        && lib
                            .rules
                            .iter()
                            .all(|item| !item.enabled && item.binding.is_none())
                );
            } else {
                assert!(
                    !lib.commands.is_empty()
                        && lib.commands.iter().all(|item| item.binding.is_none())
                );
            }
        }
        assert_eq!(
            Library::load_workspace(root, None).unwrap(),
            Library::default()
        );

        let removed = workspace.dir.join(AT_ASSETS[0].0);
        let edited = workspace.dir.join(AT_ASSETS[1].0);
        fs::remove_file(&removed).unwrap();
        fs::write(&edited, b"my edits").unwrap();
        Library::install_workspace_defaults(root).unwrap();
        assert!(!removed.exists());
        assert_eq!(fs::read(edited).unwrap(), b"my edits");
    }

    #[test]
    fn lua_examples_upgrade_preserves_existing_user_sources_and_deletions() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let workspace = Workspace::new(root).unwrap();
        install(&workspace, ".defaults-v1", ASSETS).unwrap();
        let old = workspace.dir.join("lua/preview-parameters.lua");
        fs::remove_file(&old).unwrap();
        let user = workspace.dir.join(LUA_EXAMPLES[0].0);
        fs::write(&user, b"-- user script\n").unwrap();

        Library::install_workspace_defaults(root).unwrap();
        assert!(!old.exists());
        assert_eq!(fs::read(&user).unwrap(), b"-- user script\n");
        for &(path, bytes) in &LUA_EXAMPLES[1..] {
            assert_eq!(fs::read(workspace.dir.join(path)).unwrap(), bytes);
        }

        let removed = workspace.dir.join(LUA_EXAMPLES[1].0);
        fs::remove_file(&removed).unwrap();
        Library::install_workspace_defaults(root).unwrap();
        assert!(!removed.exists());
        assert_eq!(fs::read(user).unwrap(), b"-- user script\n");
        assert_eq!(
            Library::load_workspace(root, None).unwrap(),
            Library::default()
        );
    }

    #[test]
    fn at_fixture_rules_match_one_shipped_query_and_never_their_own_output() {
        for pair in AT_ASSETS.as_chunks::<2>().0 {
            let commands = Library::from_bytes(pair[0].1).unwrap();
            let rules = Library::from_bytes(pair[1].1).unwrap();
            let matchers: Vec<_> = rules
                .rules
                .iter()
                .map(|r| Matcher::new(&r.mode, &r.pattern).unwrap())
                .collect();
            let mut hits = vec![0; matchers.len()];
            for c in commands.commands {
                let wire = c.compile().unwrap();
                let indices: Vec<_> = matchers
                    .iter()
                    .enumerate()
                    .filter_map(|(i, m)| m.find(&wire).is_some().then_some(i))
                    .collect();
                assert!(
                    indices.len() <= 1,
                    "{} matched overlapping rules: {}",
                    pair[0].0,
                    c.name
                );
                let no_end = wire.trim_ascii_end();
                assert!(
                    matchers.iter().all(|m| m.find(no_end).is_none()),
                    "{} matched without EOL: {}",
                    pair[0].0,
                    c.name
                );
                for i in indices {
                    hits[i] += 1;
                }
            }
            for (i, r) in rules.rules.iter().enumerate() {
                assert_eq!(hits[i], 1, "{}: {}", pair[1].0, r.name);
                assert!(
                    matchers.iter().all(|m| m.find(&r.reply).is_none()),
                    "fixture reply retriggers {}: {}",
                    pair[1].0,
                    r.name
                );
            }
        }
    }

    #[test]
    fn user_conflicts_and_managed_workspace_are_never_overwritten() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        Library::default().save_workspace(root).unwrap();
        let target = root.join("scripts/commands/commands.json");
        fs::write(&target, b"user content").unwrap();
        let at = root.join("scripts").join(AT_ASSETS[0].0);
        fs::write(&at, b"user AT content").unwrap();
        Library::install_workspace_defaults(root).unwrap();
        assert_eq!(fs::read(&at).unwrap(), b"user AT content");
        assert_eq!(fs::read(&target).unwrap(), b"user content");
        assert_eq!(
            Library::load_workspace(root, None).unwrap(),
            Library::default()
        );
    }
}
