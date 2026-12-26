//! Exercise the managed home and ledger fences without a service or a probe.
use super::super::{Profile, Writer};
use anyhow::Result;
use std::{cell::Cell, fs};

#[test]
fn idle_grants_are_independent_and_bound_to_the_original_home_and_ledger() -> Result<()> {
    let root = tempfile::tempdir()?;
    let root_path = usage_profile::canonical(root.path())?;
    let home = root_path.join("synthetic");
    fs::create_dir_all(home.join("sessions"))?;
    let profile = Profile::default();
    assert!(profile.managed());
    profile.admit(&home, &root_path.join("settings.json"))?;
    let path = home.join(".codex-usage/usage-ledger.sqlite3");
    let identity = usage_ledger::file_identity(&usage_ledger::open_writer(&path)?)?;
    let mut writer = Writer {
        images: Some(identity.clone()),
        audio: Some(identity.clone()),
        ..Default::default()
    };
    let entered = Cell::new(0);
    let pass = |writer: &mut Writer| {
        writer.resume_audio(&home, &profile, 8 << 20, &|| {
            entered.set(entered.get() + 1);
            true
        })
    };

    let lock = usage_ledger::try_lock_refresh(&path)?;
    assert!(pass(&mut writer).is_err());
    drop(lock);
    assert!(!pass(&mut writer)?);
    assert_eq!(entered.get(), 0);
    assert_eq!(writer.images.as_ref(), Some(&identity));

    writer.audio = Some(identity.clone());
    assert!(!pass(&mut writer)?);
    assert_eq!(entered.get(), 1);
    assert!(writer.audio.is_none());
    assert_eq!(writer.images.as_ref(), Some(&identity));
    assert!(!writer.resume_images(&home, &profile)?);
    assert!(writer.images.is_none());

    fs::rename(&path, path.with_extension("old"))?;
    let replacement = usage_ledger::file_identity(&usage_ledger::open_writer(&path)?)?;
    assert_ne!(identity, replacement);
    writer.audio = Some(identity);
    assert!(pass(&mut writer).is_err());
    assert!(writer.audio.is_none());

    // Even putting the same ledger back under a new home loses admission.
    writer.audio = Some(replacement);
    let previous = root_path.join("previous");
    fs::rename(&home, &previous)?;
    fs::create_dir_all(home.join("sessions"))?;
    fs::rename(previous.join(".codex-usage"), home.join(".codex-usage"))?;
    assert!(pass(&mut writer).is_err());
    assert!(writer.audio.is_none());
    assert_eq!(entered.get(), 1);
    Ok(())
}
