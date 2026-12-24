use super::{ID, Profile, REPORT, TIME, header, token, turn};
use anyhow::Result;
use serde_json::{Value, json};
use std::{fs, io::Write};

fn sound(call: &str, ordinal: i64, lookup: bool) -> Value {
    let tool = if lookup {
        "sound.get_audio_result"
    } else {
        "sound.generate_audio"
    };
    let arguments = if lookup {
        json!({"task_id":"offline-receipt"})
    } else {
        json!({"seconds":2.4,"caption":"private caption"})
    };
    json!({"timestamp":TIME,"type":"event_msg","ordinal":ordinal,
        "payload":{"type":"item_completed","thread_id":ID,"turn_id":"test",
            "started_at_ms":1000,"completed_at_ms":8676,
            "item":{"type":"McpToolCall","id":call,"server":"codex_apps",
                "connectorId":"connector_openai_audiogen","status":"completed","tool":tool,
                "arguments":arguments,"result":{"isError":false,"structuredContent":null,
                    "content":[{"type":"resource_link","mimeType":"audio/wav","size":460844,
                        "_meta":{"openai/downloadUrl":"private media url"}},
                        {"type":"resource_link","mimeType":"application/octet-stream","size":32},
                        {"type":"text","text":"Task ID: offline-receipt"}]}}}})
}

#[test]
fn sound_updates_the_report_without_changing_language_export() -> Result<()> {
    let p = Profile::new()?;
    fs::write(
        p.file(false),
        format!(
            "{}\n{}\n{}\n",
            header(None),
            turn(1, "gpt-6.3-astra"),
            token(2, 100)
        ),
    )?;
    let server = p.start()?;
    let before = server.get(REPORT)?;
    assert!(
        !before["html"]
            .as_str()
            .unwrap()
            .contains("Audio Generation")
    );
    let export = "/v1/agent-activity?range=all";
    let csv = server.get(export)?;
    {
        let mut log = fs::OpenOptions::new().append(true).open(p.file(false))?;
        writeln!(log, "{}", sound("create-call", 3, false))?;
        writeln!(log, "{}", sound("lookup-call", 4, true))?;
        writeln!(log, "{}", sound("create-call", 5, false))?;
    }
    assert_eq!(server.post("/v1/capture", json!({}))?["outcome"], "success");
    let check = |report: Value| {
        let html = report["html"].as_str().unwrap();
        let (_, section) = html
            .split_once(r#"data-report-section="audio-activity""#)
            .unwrap();
        let part = section.split_once("<details").unwrap().0;
        for expected in [
            "Audio Generation",
            "2.4 s",
            "7.676 s",
            "48",
            "0.003072",
            "0.0768",
        ] {
            assert!(part.contains(expected), "missing {expected}: {part}");
        }
        for private in [
            "offline-receipt",
            "private caption",
            "private media url",
            "create-call",
            "lookup-call",
        ] {
            assert!(!report.to_string().contains(private));
        }
    };
    check(server.get(REPORT)?);
    assert_eq!(server.get(export)?, csv);
    assert_eq!(p.total()?, 100);
    server.stop()?;
    let restarted = p.start()?;
    check(restarted.get(REPORT)?);
    assert_eq!(restarted.get(export)?, csv);
    assert_eq!(p.total()?, 100);
    restarted.stop()
}
