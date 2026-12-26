use super::*;
use std::{os::unix::fs::symlink, path::Path};

#[test]
fn only_exact_stage_source_and_view_arguments_are_admitted() -> Result<()> {
    let case = Case::new()?;
    let other = Case::new()?;
    let name = &case.peers[0];
    for stage in [
        case.state.clone(),
        other.stage.clone(),
        case.stage.join("."),
        case.state.join(".").join(STAGE),
        case.stage.join("..").join(STAGE),
    ] {
        assert!(merge_private(&case.state, &stage, name, None).is_err());
    }
    for invalid in [
        "fleet-0",
        "fleet-0123456789abcdef0123456789abcdeF",
        "fleet-0123456789abcdef0123456789abcdef0",
        "nested/fleet-0123456789abcdef0123456789abcdef",
    ] {
        let path = case.state.join(invalid);
        fs::create_dir_all(&path)?;
        fs::copy(case.input(0), path.join(format!("{name}.json")))?;
        assert!(merge_private(&case.state, &path, name, None).is_err());
    }
    let alias = case.state.join("fleet-00000000000000000000000000000000");
    symlink(&case.stage, &alias)?;
    assert!(merge_private(&case.state, &alias, name, None).is_err());
    let linked = case.state.join("snapshot-11111111111111111111111111111111");
    symlink(case.state.join(MAC), &linked)?;
    for mac in [
        other.mac,
        linked.join(LEDGER),
        case.state.join(MAC).join(".").join(LEDGER),
        case.state.join(MAC).join("..").join(MAC).join(LEDGER),
        fixture(&case.state, "snapshot-1")?,
        fixture(&case.state, "local")?,
        fixture(&case.state, "snapshot-aabbccddeeff0011223344556677889A")?,
    ] {
        assert!(merge_private(&case.state, &case.stage, "all", Some(&mac)).is_err());
    }
    assert!(merge_private(&case.state, &case.stage, "all", None).is_err());
    assert!(merge_private(&case.state, &case.stage, name, Some(&case.mac)).is_err());
    assert!(merge_private(&case.state, &case.stage, "../all", None).is_err());
    assert!(merge_private(Path::new("."), &case.stage, name, None).is_err());
    fs::set_permissions(&case.state, fs::Permissions::from_mode(0o755))?;
    assert!(case.all().is_err());
    case.clean()
}

#[test]
fn paths_cannot_redirect_the_writer_or_its_inputs() -> Result<()> {
    let case = Case::new()?;
    let output = case.stage.join("all");
    symlink(&case.mac, &output)?;
    assert!(case.all().is_err());
    assert!(output.is_symlink());
    fs::remove_file(output)?;
    let sidecar = case.mac.with_file_name("usage-ledger.sqlite3-shm");
    symlink(&case.mac, &sidecar)?;
    assert!(case.all().is_err());
    fs::remove_file(sidecar)?;
    let link = case.state.join("hardlink");
    fs::hard_link(&case.mac, &link)?;
    assert!(case.all().is_err());
    fs::remove_file(link)?;
    let path = case.input(1);
    fs::remove_file(&path)?;
    symlink(case.input(0), &path)?;
    assert!(case.all().is_err());
    fs::remove_file(&path)?;
    fs::hard_link(case.input(0), &path)?;
    assert!(case.all().is_err());
    case.clean()
}

#[test]
fn private_peer_transport_and_invalid_facts_fail_without_output_or_diagnostics() -> Result<()> {
    let case = Case::new()?;
    let path = case.input(1);
    let reject = || -> Result<()> {
        let error = case.all().unwrap_err();
        assert_eq!(format!("{error:#}"), "private fleet merge refused");
        case.clean()
    };
    fs::File::create(&path)?.set_len(48 * 1024 * 1024 + 1)?;
    reject()?;
    for (pointer, value) in [
        ("/capture/1", json!("failed")),
        ("/tables/project/0/2", json!("Caf\u{e9}")),
        ("/audio/events/0/5", json!(7)),
        ("/tables/usage/0/10", json!(i64::MAX)),
        ("/tables/image/0/20", json!(r#"{"SECRET":42}"#)),
    ] {
        let mut data = peer(&case.peers[1]);
        *data.pointer_mut(pointer).unwrap() = value;
        fs::write(&path, data.to_string())?;
        reject()?;
    }
    // A zero identity can be internally consistent but is still forbidden
    // by the audio contract. Remapping must not turn it into a positive ID.
    for pointers in [
        &[
            "/tables/generation/0/0",
            "/tables/usage/0/0",
            "/tables/image/0/0",
            "/audio/events/0/0",
        ][..],
        &[
            "/tables/project/0/0",
            "/tables/task/0/3",
            "/tables/context/0/1",
            "/tables/image/0/8",
            "/audio/events/0/5",
        ],
    ] {
        let mut data = peer(&case.peers[1]);
        for pointer in pointers {
            *data.pointer_mut(pointer).unwrap() = json!(0);
        }
        fs::write(&path, data.to_string())?;
        reject()?;
    }
    let raw = peer(&case.peers[1]).to_string();
    fs::write(
        &path,
        raw.replace(r#""version":1"#, r#""version":1,"version":1"#),
    )?;
    reject()
}
