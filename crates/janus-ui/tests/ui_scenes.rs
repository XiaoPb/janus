use std::collections::{BTreeMap, BTreeSet};

#[test]
fn r54_scene_baseline_has_unique_ids_and_expected_module_counts() {
    let index: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/r54-scenes.json")).expect("R5.4 scene index");
    let scenes = index["scenes"].as_array().expect("scene array");
    let expected = BTreeMap::from([
        ("home", 2),
        ("uart", 17),
        ("ble", 10),
        ("tcp", 10),
        ("mqtt", 9),
        ("protocols", 11),
        ("plot", 34),
        ("tools", 13),
        ("settings", 9),
    ]);
    assert_eq!(index["total"].as_u64(), Some(115));
    assert_eq!(scenes.len(), 115);
    let mut ids = BTreeSet::new();
    let mut actual = BTreeMap::new();
    for scene in scenes {
        let id = scene["id"].as_str().expect("scene id");
        assert_ne!(id, "home-compact", "alias is not an acceptance case");
        assert!(ids.insert(id), "duplicate scenario {id}");
        assert!(scene["title"].as_str().is_some_and(|t| !t.is_empty()));
        let route = id.split('-').next().unwrap();
        *actual.entry(route).or_default() += 1;
    }
    assert_eq!(actual, expected);
}
