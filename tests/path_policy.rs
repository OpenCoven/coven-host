use coven_host::{excluded, validate_path};

#[test]
fn only_canonical_public_castle_paths_are_accepted() {
    for name in ["files/a_b-9.txt", "results/deep/_x", "files/com10"] {
        assert!(validate_path(name).is_ok(), "{name}");
    }
    for name in [
        "files",
        "/files/a",
        "files/../outside",
        "files/A",
        "files/aux.txt",
        "files/a.",
        "results/vendor/a",
        "files/key.PEM",
        "files/a:b",
        "files/a%2fb",
        "files/secrets-config",
    ] {
        assert!(validate_path(name).is_err(), "{name}");
    }
    assert!(excluded("Credentials.json"));
}

/// A familiar's identity and Ward files are never Castle content, at any depth
/// and in any ASCII case. Names that merely contain them stay usable.
#[test]
fn identity_and_ward_files_are_never_castle_paths() {
    for name in [
        "SOUL.md",
        "soul.md",
        "Soul.MD",
        "IDENTITY.md",
        "identity.md",
        "Identity.Md",
        "ward.toml",
        "WARD.TOML",
        "Ward.toml",
    ] {
        assert!(excluded(name), "{name}");
    }
    for path in [
        "files/soul.md",
        "files/identity.md",
        "files/ward.toml",
        "results/soul.md",
        "files/familiar/deep/identity.md",
        "results/a/b/ward.toml",
    ] {
        assert!(validate_path(path).is_err(), "{path}");
    }
    for name in [
        "soul.md.txt",
        "my-soul.md",
        "identity.markdown",
        "ward.toml.example",
        "wardrobe.toml",
        "soul",
    ] {
        assert!(!excluded(name), "{name}");
        assert!(validate_path(&format!("files/{name}")).is_ok(), "{name}");
    }
}

#[test]
fn castle_ids_are_canonical_portable_directory_and_route_components() {
    use coven_host::CastleId;
    for id in ["a", "demo", "research-2", &"a".repeat(63)] {
        assert_eq!(id.parse::<CastleId>().unwrap().as_str(), id);
    }
    for id in [
        "",
        ".",
        "..",
        "Research",
        "a/b",
        "a%2fb",
        "a?b",
        "foo.",
        "1a",
        "-a",
        "a-",
        "nul",
        "com9",
        "lpt1",
        &"a".repeat(64),
    ] {
        assert!(id.parse::<CastleId>().is_err(), "{id}");
    }
}

#[test]
fn local_file_quota_is_counted_per_castle_across_files_and_results() -> anyhow::Result<()> {
    use coven_host::{Client, MAX_FILES};
    use std::fs;

    let temp = tempfile::tempdir()?;
    let base = temp.path().canonicalize()?;
    let root = base.join("Coven");
    let state = base.join("state");
    let demo = Client::new(&state);
    let research = Client::new(&state).for_castle(&"research".parse()?);
    demo.initialize(&root)?;
    research.initialize(&root)?;

    let research_files = root.join("Castles/research/files");
    for index in 0..MAX_FILES {
        fs::write(research_files.join(format!("note-{index}")), b"research")?;
    }
    fs::write(root.join("Castles/demo/files/note-0"), b"demo")?;
    assert_eq!(research.status()?["pendingPaths"], MAX_FILES);
    assert_eq!(demo.status()?["pendingPaths"], 1);

    let extra = root.join("Castles/research/results/extra");
    fs::write(&extra, b"result")?;
    let over_quota = research.status()?;
    assert!(over_quota["pendingPaths"].is_null());
    assert!(
        over_quota["error"]
            .as_str()
            .unwrap()
            .contains("local Castle exceeds")
    );
    assert_eq!(demo.status()?["pendingPaths"], 1);

    fs::remove_file(extra)?;
    assert_eq!(research.status()?["pendingPaths"], MAX_FILES);
    Ok(())
}

#[test]
fn protected_components_are_typed_at_every_supported_depth() {
    for namespace in ["files", "results"] {
        for depth in 0..15 {
            for name in [
                "soul.md",
                "SOUL.md",
                "IdEnTiTy.Md",
                "identity.md",
                "ward.toml",
                "Ward.TOML",
            ] {
                let path = format!("{namespace}/{}{name}", "d/".repeat(depth));
                let error = validate_path(&path).unwrap_err();
                assert!(error.is::<coven_host::ProtectedPath>(), "{path}");
                if depth < 14 {
                    let error = validate_path(&format!("{path}/note.md")).unwrap_err();
                    assert!(error.is::<coven_host::ProtectedPath>(), "{path}");
                }
            }
        }
    }
    assert!(
        !validate_path("files/.private")
            .unwrap_err()
            .is::<coven_host::ProtectedPath>()
    );
}
