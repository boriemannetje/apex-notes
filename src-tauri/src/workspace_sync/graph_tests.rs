fn upkeep(root: &Path, export: Export) -> Result<(Vec<String>, usize, usize), ImportFailure> {
    super::super::import_export(root, "fixture", export, true)
}

#[test]
fn graph_sync_reconciles_generated_entries_around_local_edits_and_repeats_cleanly() {
    let fixture = Fixture::new();
    let root = &fixture.0;
    let first_layout = r#"{"a.md":{"x":1,"y":1},"b.md":{"x":2,"y":2},"gone.md":{"x":3,"y":3}}"#;
    let next_layout = r#"{"a.md":{"x":10,"y":1},"b.md":{"x":20,"y":2},"gone.md":{"x":30,"y":3},"new.md":{"x":4,"y":4}}"#;
    let first_shapes =
        r#"{"version":1,"items":[{"id":"frame","type":"circle","cx":0,"cy":0,"radius":1}]}"#;
    let next_shapes = first_shapes.replace("\"radius\":1", "\"radius\":2");
    let ink = r#"{"id":"ink","type":"text","x":0,"y":5,"text":"mine"}"#;
    let local_shapes = first_shapes.replace("]}", &format!(",{ink}]}}"));
    let local_layout =
        r#"{"a.md":{"x":1.0,"y":1.0},"b.md":{"x":99,"y":2},"mine.md":{"x":42,"y":1}}"#;
    upkeep(
        root,
        export(&[
            ("layout.json", first_layout),
            ("annotations.json", first_shapes),
        ]),
    )
    .unwrap();
    fs::write(root.join("layout.json"), local_layout).unwrap();
    fs::write(root.join("annotations.json"), local_shapes).unwrap();
    let apply = || {
        upkeep(
            root,
            export(&[
                ("layout.json", next_layout),
                ("annotations.json", &next_shapes),
            ]),
        )
        .unwrap()
    };
    let (conflicts, updates, _) = apply();
    assert_eq!(
        updates, 2,
        "update both generated sidecars even with unrelated custom data"
    );
    assert_eq!(conflicts.len(), 1);
    assert_eq!(
        fs::read_to_string(root.join(&conflicts[0])).unwrap(),
        next_layout
    );
    let load = |name| -> serde_json::Value {
        serde_json::from_slice(&fs::read(root.join(name)).unwrap()).unwrap()
    };
    let layout = load("layout.json");
    for (name, x) in [
        ("a.md", 10.),
        ("b.md", 99.),
        ("mine.md", 42.),
        ("new.md", 4.),
    ] {
        assert_eq!(layout[name]["x"].as_f64(), Some(x));
    }
    assert!(layout.get("gone.md").is_none());
    let shapes = load("annotations.json");
    assert_eq!(shapes["items"][0]["radius"].as_f64(), Some(2.));
    assert_eq!(shapes["items"][1]["text"], "mine");
    assert_eq!(
        fs::read_to_string(
            root.join(".apex-sync-backups")
                .join(hash(local_layout.as_bytes()))
                .join("layout.json")
        )
        .unwrap(),
        local_layout
    );
    let saved = fs::read(root.join("layout.json")).unwrap();
    let repeat = apply();
    assert_eq!(repeat.1, 0);
    assert_eq!(fs::read(root.join("layout.json")).unwrap(), saved);

    // Replacing an unedited incoming frame in the same generation must not
    // absorb a separate local move or local deletion as a later remote baseline.
    let later = next_layout
        .replace("\"x\":20", "\"x\":21")
        .replace("\"x\":10", "\"x\":11");
    upkeep(root, export(&[("layout.json", &later)])).unwrap();
    assert_eq!(load("layout.json")["a.md"]["x"].as_f64(), Some(11.));
    assert_eq!(load("layout.json")["b.md"]["x"].as_f64(), Some(99.));
}

#[test]
fn superseded_target_is_archived_only_with_matching_content_and_an_installed_diary_day() {
    let fixture = Fixture::new();
    let root = &fixture.0;
    let archived = "milestone-date-2030-01-02.md";
    let edited = "milestone-date-2030-01-03.md";
    let blocked = "milestone-date-2030-01-04.md";
    let linked = "milestone-date-2030-01-05.md";
    let missing = "milestone-date-2030-01-06.md";
    let target_files = [
        (linked, "target"),
        (missing, "target"),
        ("parent.md", "original reference"),
        (archived, "generated target"),
        (edited, "generated target"),
        (blocked, "generated target"),
        ("absent.md", "ordinary note"),
    ];
    upkeep(root, export(&target_files)).unwrap();
    fs::write(root.join(edited), "personal addition").unwrap();
    fs::remove_file(root.join(missing)).unwrap();
    fs::write(
        root.join("parent.md"),
        "Attaching [[notes/Milestone-Date-2030-01-05.md|my plan]]",
    )
    .unwrap();
    fs::write(root.join("day-2030-01-04.md"), "untracked local collision").unwrap();
    upkeep(
        root,
        export(&[
            ("day-2030-01-02.md", "journal"),
            ("day-2030-01-03.md", "journal"),
            ("day-2030-01-04.md", "journal"),
            ("day-2030-01-05.md", "journal"),
            ("day-2030-01-06.md", "journal"),
            ("parent.md", "upstream removed its link"),
        ]),
    )
    .unwrap();
    assert!(
        !root.join(archived).exists(),
        "the real diary day replaces the generated target"
    );
    assert_eq!(
        fs::read_to_string(
            root.join(".apex-sync-backups")
                .join(hash(b"generated target"))
                .join(archived)
        )
        .unwrap(),
        "generated target"
    );
    assert_eq!(
        fs::read_to_string(root.join(edited)).unwrap(),
        "personal addition"
    );
    assert!(root.join(blocked).exists());
    assert!(
        root.join(linked).exists(),
        "a preserved note still links through the placeholder"
    );
    let state: ImportState =
        serde_json::from_slice(&fs::read(root.join(".apex-sync-state-fixture.json")).unwrap())
            .unwrap();
    assert!(!state.hashes.contains_key(archived));
    assert!(!state.hashes.contains_key(missing));
    assert!(root.join("absent.md").exists());
    let manifest: Vec<String> =
        serde_json::from_slice(&fs::read(root.join("manifest.json")).unwrap()).unwrap();
    assert!(!manifest.contains(&archived.to_string()));
    assert!(manifest.contains(&edited.to_string()));
}

#[test]
fn legacy_hash_without_source_preserves_ambiguous_edits_while_new_entries_can_advance() {
    let fixture = Fixture::new();
    let root = &fixture.0;
    let original = r#"{"a.md":{"x":1}}"#;
    let next = r#"{"a.md":{"x":10},"new.md":{"x":2}}"#;
    // The disabled connection records only a whole-file digest as in v0.1.11.
    import_export(
        root,
        "fixture",
        export(&[("a.md", "A"), ("layout.json", original)]),
    )
    .unwrap();
    fs::write(
        root.join("layout.json"),
        r#"{"a.md":{"x":99},"private.md":{"x":44}}"#,
    )
    .unwrap();
    let result = upkeep(
        root,
        export(&[("a.md", "A"), ("new.md", "new"), ("layout.json", next)]),
    )
    .unwrap();
    assert_eq!(result.0.len(), 1);
    let load = || {
        serde_json::from_slice::<serde_json::Value>(&fs::read(root.join("layout.json")).unwrap())
            .unwrap()
    };
    assert_eq!(load()["a.md"]["x"].as_f64(), Some(99.));
    assert_eq!(load()["new.md"]["x"].as_f64(), Some(2.));
    let later = next.replace(r#""x":2"#, r#""x":3"#);
    upkeep(root, export(&[("layout.json", &later)])).unwrap();
    assert_eq!(load()["a.md"]["x"].as_f64(), Some(99.));
    assert_eq!(load()["new.md"]["x"].as_f64(), Some(3.));
}

#[test]
fn failed_manifest_save_restores_notes_graph_and_last_remote_baseline() {
    let fixture = Fixture::new();
    let root = &fixture.0;
    let target = "milestone-date-2030-01-02.md";
    upkeep(
        root,
        export(&[
            (target, "target"),
            ("layout.json", r#"{"milestone-date-2030-01-02.md":{"x":3}}"#),
        ]),
    )
    .unwrap();
    let manifest = fs::read(root.join("manifest.json")).unwrap();
    let baseline = root.join(".apex-sync-baselines/fixture/layout.json");
    let original = fs::read(&baseline).unwrap();
    let state_path = root.join(".apex-sync-state-fixture.json");
    let state = fs::read(&state_path).unwrap();
    let copy = keep_copy(root, ".apex-sync-backups", "manifest.json", &manifest).unwrap();
    fs::write(root.join(copy), "inconsistent backup").unwrap();
    let result = upkeep(
        root,
        export(&[
            ("day-2030-01-02.md", "journal"),
            ("layout.json", r#"{"day-2030-01-02.md":{"x":8}}"#),
        ]),
    )
    .unwrap_err();
    assert!(!result.partial);
    assert_eq!(fs::read_to_string(root.join(target)).unwrap(), "target");
    assert!(!root.join("day-2030-01-02.md").exists());
    assert_eq!(fs::read(root.join("layout.json")).unwrap(), original);
    assert_eq!(fs::read(baseline).unwrap(), original);
    assert_eq!(fs::read(state_path).unwrap(), state);
}
