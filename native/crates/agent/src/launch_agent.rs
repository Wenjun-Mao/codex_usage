use crate::private;
use anyhow::{Context, Result, ensure};
use plist::Value;
use std::path::Path;

const LABEL: &str = "com.wenjunmao.codex-usage-agent";

fn recognized(bytes: &[u8]) -> bool {
    let Ok(Value::Dictionary(dict)) = Value::from_reader(std::io::Cursor::new(bytes)) else {
        return false;
    };
    if dict.get("Label").and_then(Value::as_string) != Some(LABEL) {
        return false;
    }
    let Some(Value::Array(args)) = dict.get("ProgramArguments") else {
        return false;
    };
    let Some(args) = args
        .iter()
        .map(Value::as_string)
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    let Some((command, arguments)) = args.split_first() else {
        return false;
    };
    if dict
        .get("Program")
        .is_some_and(|val| val.as_string() != Some(*command))
    {
        return false;
    }
    super::recognized(command, arguments)
}

fn number(s: &str) -> bool {
    s == "-"
        || (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        || s.strip_prefix("0x")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_hexdigit()))
}

// An unsuccessful bootout is not evidence of absence. Accept only the known
// launchctl registry grammar, including parent/event columns.
fn absent(output: &str, domain: &str) -> bool {
    if !output.starts_with(&format!("{domain} = {{\n")) || !output.trim_end().ends_with("\n}") {
        return false;
    }
    let mut maps = output.split("\n\tservices = {\n");
    maps.next();
    let Some(rest) = maps.next() else {
        return false;
    };
    if maps.next().is_some() {
        return false;
    }
    let mut lines = rest.lines();
    for line in lines.by_ref() {
        if line == "\t}" {
            return lines.last() == Some("}");
        }
        let cols: Vec<_> = line.split_whitespace().collect();
        if !(3..=5).contains(&cols.len()) || !number(cols[0]) {
            return false;
        }
        let label = cols.last().unwrap();
        if *label == LABEL
            || !label.as_bytes()[0].is_ascii_alphanumeric()
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
        {
            return false;
        }
        for col in &cols[1..cols.len() - 1] {
            if !number(col)
                && !matches!(
                    col.as_bytes(),
                    [b'A'..=b'Z'] | [b'(', b'a'..=b'z', b'a'..=b'z', b')']
                )
            {
                return false;
            }
        }
    }
    false
}

fn registration(
    path: &Path,
    domain: &str,
    uninstall: bool,
    mut run: impl FnMut(&[&str]) -> Result<(bool, Vec<u8>)>,
) -> Result<serde_json::Value> {
    let name = path.to_str().context("invalid LaunchAgent path")?;
    let Some(bytes) = private::read(path)? else {
        return Ok(super::status(true, false, false, name));
    };
    let known = recognized(&bytes);
    if !uninstall {
        return Ok(super::status(true, true, known, name));
    }
    ensure!(known, "refusing to remove an unrecognized LaunchAgent");
    let (ok, _) = run(&["bootout", domain, name])?;
    if !ok {
        let (ok, registry) = run(&["print", domain])?;
        ensure!(
            ok && absent(std::str::from_utf8(&registry)?, domain),
            "could not verify LaunchAgent stopped; registration was kept"
        );
    }
    ensure!(
        private::read(path)?.as_ref() == Some(&bytes),
        "LaunchAgent changed; registration was kept"
    );
    std::fs::remove_file(path)?;
    Ok(super::status(true, false, false, name))
}

#[cfg(target_os = "macos")]
pub(super) fn control(uninstall: bool) -> Result<serde_json::Value> {
    let path = usage_profile::managed::launch_agents()?.join(format!("{LABEL}.plist"));
    // SAFETY: getuid has no preconditions.
    let domain = format!("gui/{}", unsafe { libc::getuid() });
    registration(&path, &domain, uninstall, |args| {
        super::execute(std::process::Command::new("/bin/launchctl").args(args))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retirement_proves_identity_and_absence() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("agent.plist");
        let write = |cmd: &str| {
            let mut dict = plist::Dictionary::new();
            dict.insert("Label".into(), LABEL.into());
            dict.insert(
                "ProgramArguments".into(),
                Value::Array(vec![cmd.into(), "--background".into()]),
            );
            Value::Dictionary(dict).to_file_xml(&path).unwrap();
        };
        write("/missing/codex-usage-agent-evil");
        assert!(registration(&path, "gui/501", true, |_| panic!()).is_err());
        write("/missing/codex-usage-agent");
        assert_eq!(
            registration(&path, "gui/501", false, |_| panic!())?["recognized"],
            true
        );
        for row in [
            "0 ??? other",
            &format!("0 M D {LABEL}"),
            "0x11258b M A other",
        ] {
            let result = registration(&path, "gui/501", true, |args| {
                if args[0] == "bootout" {
                    return Ok((false, vec![]));
                }
                assert_eq!(args, ["print", "gui/501"]);
                Ok((
                    true,
                    format!("gui/501 = {{\n\tservices = {{\n\t\t{row}\n\t}}\n}}\n").into_bytes(),
                ))
            });
            assert_eq!(result.is_err(), path.exists());
        }
        assert!(!path.exists());
        Ok(())
    }
}
