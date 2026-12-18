use super::*;

#[test]
fn every_byte_boundary_including_scalar_escape_and_utf8() {
    let text = format!(
        r#"{{"type":"response_item","payload":{{"type":"message","content":[{{"text":"PRIVATE{}\u00bf\n\"\\","other":[false,null,-0.12e+12]}}],"role":"assistant","internal_chat_message_metadata_passthrough":{{"turn_id":"turn-0"}}}},"timestamp":"2026-10-08T12:00:02Z"}}"#,
        "\u{1f33f}"
    );
    let bytes = text.as_bytes();
    for at in 0..=bytes.len() {
        let mut p = Projection::default();
        p.feed(&bytes[..at]);
        let snapshot = serde_json::to_string(&p).unwrap();
        assert!(!snapshot.contains("PRIVATE"));
        let mut restored: Projection = serde_json::from_str(&snapshot).unwrap();
        restored.feed(&bytes[at..]);
        assert!(restored.complete(), "split {at}");
        assert_eq!(
            restored.value,
            json!({"type":"response_item","timestamp":"2026-10-08T12:00:02Z","payload":{
            "type":"message","role":"assistant","internal_chat_message_metadata_passthrough":{"turn_id":"turn-0"}}})
        );
    }
}

#[test]
fn invalid_structure_does_not_publish_header_evidence() {
    for raw in [
        br#"{"type":"response_item","type":"response_item"}"#.as_slice(),
        br#"{"payload":{"role":"assistant","role":"assistant"}}"#,
        br#"{"ignore":[1,]}"#,
        br#"{"ignore":"bad\z"}"#,
        br#"{"ignore":00}"#,
        br#"{"ignore":1e+}"#,
        br#"{"ignore":truee}"#,
        br#"{"payload":false}"#,
        b"{\"ignore\":\"\xff\"}",
        b"{}{}",
    ] {
        let mut p = Projection::default();
        p.feed(raw);
        assert!(!p.complete());
    }
    for raw in [
        format!(r#"{{"type":"{}"}}"#, "x".repeat(257)),
        format!(r#"{{"ignore":{}1{}}}"#, "[".repeat(64), "]".repeat(64)),
    ] {
        let mut p = Projection::default();
        p.feed(raw.as_bytes());
        assert!(!p.complete());
    }
}
