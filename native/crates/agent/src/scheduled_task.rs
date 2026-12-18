use anyhow::{Result, ensure};
use roxmltree::Node;

const NS: &str = "http://schemas.microsoft.com/windows/2004/02/mit/task";
const NAME: &str = "Codex Usage Agent";

fn decode(bytes: &[u8]) -> Result<String> {
    if bytes.starts_with(&[0xff, 0xfe])
        || bytes.starts_with(&[0xfe, 0xff])
        || bytes.iter().take(80).any(|&b| b == 0)
    {
        let (words, tail) = bytes.as_chunks::<2>();
        ensure!(tail.is_empty(), "invalid task XML");
        let big = bytes.starts_with(&[0xfe, 0xff]);
        let chars = words
            .iter()
            .map(|w| {
                if big {
                    u16::from_be_bytes([w[0], w[1]])
                } else {
                    u16::from_le_bytes([w[0], w[1]])
                }
            })
            .collect::<Vec<_>>();
        Ok(String::from_utf16(&chars)?
            .trim_start_matches('\u{feff}')
            .into())
    } else {
        Ok(std::str::from_utf8(bytes)?
            .trim_start_matches('\u{feff}')
            .into())
    }
}

fn one<'a, 'b>(parent: Node<'a, 'b>, tag: &str) -> Option<Node<'a, 'b>> {
    let mut nodes = parent.children().filter(|n| n.has_tag_name((NS, tag)));
    let node = nodes.next()?;
    nodes.next().is_none().then_some(node)
}

fn recognized(xml: &str) -> Option<bool> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let root = doc.root_element();
    if !root.has_tag_name((NS, "Task")) {
        return None;
    }
    let description = one(one(root, "RegistrationInfo")?, "Description")?.text()?;
    let actions = one(root, "Actions")?;
    if description != "Captures local Codex usage into the Codex Usage ledger."
        || actions.children().filter(Node::is_element).count() != 1
    {
        return None;
    }
    let action = one(actions, "Exec")?;
    let command = one(action, "Command")?;
    let args = one(action, "Arguments")?;
    if command.children().count() != 1 || args.children().count() != 1 {
        return None;
    }
    Some(super::recognized(
        command.text()?,
        &args.text()?.split_whitespace().collect::<Vec<_>>(),
    ))
}

fn registration(
    uninstall: bool,
    mut run: impl FnMut(&[&str]) -> Result<(bool, Vec<u8>)>,
) -> Result<serde_json::Value> {
    let query = ["/Query", "/TN", NAME, "/XML"];
    let (installed, bytes) = run(&query)?;
    if !installed {
        ensure!(!uninstall, "cannot confirm a registered legacy task");
        return Ok(super::status(
            true,
            false,
            false,
            "No accessible legacy task.",
        ));
    }
    let known = recognized(&decode(&bytes)?) == Some(true);
    if !uninstall {
        return Ok(super::status(true, true, known, ""));
    }
    ensure!(known, "refusing to remove an unrecognized Scheduled Task");
    let _ = run(&["/End", "/TN", NAME])?;
    let (ok, latest) = run(&query)?;
    ensure!(ok && latest == bytes, "task changed; registration was kept");
    ensure!(
        run(&["/Delete", "/TN", NAME, "/F"])?.0,
        "could not delete Scheduled Task"
    );
    Ok(super::status(true, false, false, ""))
}

#[cfg(windows)]
pub(super) fn control(uninstall: bool) -> Result<serde_json::Value> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
    let mut buf = [0u16; 1024];
    // SAFETY: capacity is measured in UTF-16 units.
    let n = unsafe {
        windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(
            buf.as_mut_ptr(),
            buf.len() as u32,
        )
    } as usize;
    ensure!(n > 0 && n < buf.len(), "system directory unavailable");
    let tool = PathBuf::from(OsString::from_wide(&buf[..n])).join("schtasks.exe");
    registration(uninstall, |args| {
        super::execute(std::process::Command::new(&tool).args(args))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_only_single_exact_task() -> Result<()> {
        let xml = format!(
            r#"<Task xmlns="{NS}"><RegistrationInfo><Description>Captures local Codex usage into the Codex Usage ledger.</Description></RegistrationInfo><Actions><Exec><Command>C:\bin\codex-usage-agent.exe</Command><Arguments>--background</Arguments></Exec></Actions></Task>"#
        );
        for wrong in [
            xml.replace(".exe", "x.exe"),
            xml.replace("</Actions>", "<Exec/></Actions>"),
            xml.replace(NS, "other"),
        ] {
            assert!(
                registration(true, |args| {
                    assert_eq!(args[0], "/Query");
                    Ok((true, wrong.as_bytes().into()))
                })
                .is_err()
            )
        }
        let bytes = format!("\u{feff}{xml}")
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        let mut commands = vec![];
        registration(true, |args| {
            commands.push(args[0].to_owned());
            Ok((true, bytes.clone()))
        })?;
        assert_eq!(commands, ["/Query", "/End", "/Query", "/Delete"]);
        Ok(())
    }
}
