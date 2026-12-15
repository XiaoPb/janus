use janus_tools::automation::Library;
use std::path::Path;

#[test]
fn builtins_are_importable_and_disabled_by_default() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/automation");
    let commands = Library::load(&root.join("commands.json")).unwrap();
    assert_eq!(
        commands
            .commands
            .iter()
            .map(|cmd| cmd.compile().unwrap())
            .collect::<Vec<_>>(),
        [
            b"AT\r\n".to_vec(),
            b"AT+GMR\r\n".to_vec(),
            b"*IDN?\n".to_vec(),
            b"PING\n".to_vec()
        ]
    );
    let rules = Library::load(&root.join("reply-rules.json")).unwrap();
    assert_eq!(rules.rules.len(), 1);
    assert!(!rules.rules[0].enabled);
    assert_eq!(rules.rules[0].reply, b"PONG\n");
    let temp = tempfile::tempdir().unwrap();
    for bundle in [commands, rules] {
        let path = temp.path().join("roundtrip.json");
        bundle.save(&path).unwrap();
        assert_eq!(Library::load(&path).unwrap(), bundle);
    }
}
