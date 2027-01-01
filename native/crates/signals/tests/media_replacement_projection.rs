//! Exercise the production streaming parser directly: its byte boundary
//! and checkpoint format are private to the signal recovery worker.
#[path = "../src"]
mod source {
    #[allow(dead_code)]
    pub mod projection;
}

use serde_json::{Value, json};
use source::projection::{Compaction, Projection};

fn restart(raw: &[u8], stride: usize) -> Value {
    let mut projection = Projection::default();
    for chunk in raw.chunks(stride) {
        projection.feed(chunk);
        let state = serde_json::to_string(&projection).unwrap();
        assert!(state.len() < 12_000);
        assert!(!state.contains("private") && !state.contains("FAKE"));
        projection = serde_json::from_str(&state).unwrap();
    }
    assert!(projection.complete(), "stride={stride}");
    projection.value
}

#[test]
fn late_turn_survives_content_escapes_and_repeated_checkpoint_restarts() {
    let content = json!([
        {"text":"private\\escape \" fake turn_id \u{4e2d} ".repeat(200)},
        {"nested":[null,true,false,-123.5e22,{"turn_id":"FAKE"}]}
    ]);
    let raw = format!(
        r#"{{"timestamp":"2026-10-08T12:00:00Z","type":"response_item","payload":{{
        "type":"message","role":"assistant","content":{content},
        "internal_chat_message_metadata_passthrough":{{"turn_id":"real-turn"}}}}}}"#
    )
    .replace('\n', "");
    let expected = json!({"timestamp":"2026-10-08T12:00:00Z","type":"response_item",
        "payload":{"type":"message","role":"assistant",
        "internal_chat_message_metadata_passthrough":{"turn_id":"real-turn"}}});
    for stride in [1, 2, 7, 4096] {
        assert_eq!(restart(raw.as_bytes(), stride), expected);
    }
}

#[test]
fn invalid_grammar_or_conflicting_headers_never_produce_complete_evidence() {
    for raw in [
        br#"{"type":"response_item","type":"event_msg"}"#.as_slice(),
        br#"{"payload":{"turn_id":"A","turn_id":"B"}}"#,
        br#"{"payload":[]}"#,
        br#"{"type":123}"#,
        br#"{"payload":{"content":"bad\z"}}"#,
        b"{\"payload\":{\"content\":\"bad\x01\"}}",
        b"{\"payload\":{\"content\":\"bad\xff\"}}",
        br#"{"payload":{"content":01}}"#,
        br#"{"payload":{"content":1.}}"#,
        br#"{"payload":{"content":1e+}}"#,
        br#"{"payload":{"content":tru}}"#,
        br#"{"payload":{"content":[1,]}}"#,
        br#"{"payload":{"content":{ "a":1,}}}"#,
        br#"{"payload":{}}{}"#,
    ] {
        for stride in [raw.len(), 1] {
            let mut p = Projection::default();
            for chunk in raw.chunks(stride) {
                p.feed(chunk);
                p = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
            }
            assert!(!p.complete(), "{raw:?}");
        }
    }
}

#[test]
fn excessive_depth_fails_closed_but_large_ignored_keys_and_values_are_bounded() {
    let mut p = Projection::default();
    p.feed(br#"{"payload":{"content":"#);
    p.feed(&[b'['; 65]);
    let state = serde_json::to_value(&p).unwrap();
    assert_eq!(state["error"], true);
    assert!(state.to_string().len() < 200);
    assert!(!p.complete());

    let mut p = Projection::default();
    p.feed(br#"{"payload":{"content":""#);
    p.feed(&vec![b'x'; 1_000_000]);
    assert!(serde_json::to_vec(&p).unwrap().len() < 2000 && !p.complete());
    p.feed(br#"",""#);
    p.feed(&vec![b'x'; 100_000]);
    p.feed(br#"":null,"role":"assistant"}}"#);
    assert!(p.complete());
    assert_eq!(p.value, json!({"payload":{"role":"assistant"}}));
}

#[test]
fn ignored_number_checkpoint_keeps_grammar_but_not_digits() {
    let mut p = Projection::default();
    p.feed(br#"{"payload":{"content":123456789123456789"#);
    let state = serde_json::to_string(&p).unwrap();
    assert!(!state.contains("123456"));
    let mut resumed: Projection = serde_json::from_str(&state).unwrap();
    resumed.feed(b"}}");
    assert!(resumed.complete());
    assert_eq!(resumed.value, json!({"payload":{}}));
}

// Enumerate every field order rather than depending on a shuffled map's
// serialization order. Reuse the bytes in all three chunking modes.
fn orders(mut fields: Vec<String>, start: usize, visit: &mut impl FnMut(String)) {
    if start == fields.len() {
        visit(format!("{{{}}}", fields.join(",")));
        return;
    }
    for i in start..fields.len() {
        fields.swap(start, i);
        orders(fields.clone(), start + 1, visit);
        fields.swap(start, i);
    }
}

#[test]
fn reordered_nullable_headers_match_whole_object_after_every_chunk() {
    for (index, meta) in [
        Value::Null,
        json!({}),
        json!({"turn_id":null}),
        json!({"turn_id":"known-turn"}),
    ]
    .into_iter()
    .enumerate()
    {
        let mut n = 0;
        orders(vec![
            r#""type":"message""#.into(),
            r#""role":"assistant""#.into(),
            format!(r#""internal_chat_message_metadata_passthrough":{meta}"#),
            r#""content":["private\\escaped \" \u4e2d",{"turn_id":"FAKE","nested":[null,true,-1.23e30]}]"#.into()
        ], 0, &mut |body| {
            orders(vec![
                r#""type":"response_item""#.into(),
                r#""timestamp":"2026-10-08T12:00:00Z""#.into(),
                format!(r#""payload":{body}"#)
            ], 0, &mut |mut raw| {
                if (n + index) % 2 == 0 {
                    raw = raw.replace("\\u4e2d", "\u{4e2d}");
                }
                let mut expected: Value = serde_json::from_str(&raw).unwrap();
                expected["payload"].as_object_mut().unwrap().remove("content");
                for stride in [1, 7, 4096] {
                    assert_eq!(restart(raw.as_bytes(), stride), expected);
                }
                n += 1;
            });
        });
        assert_eq!(n, 144);
    }
}

#[test]
fn compaction_restarts_at_byte_splits_without_retaining_body_keys_or_strings() {
    let header =
        br#"{"timestamp":"2027-01-01T02:50:00Z","ordinal":42,"type":"compacted","payload":{"#;
    let mut c = Compaction::start(header).unwrap();
    let body = r#""private-key":["private-text","braces }]",{"type":"FAKE","n":-1.2e+3,"v":"\u4e2d"}],"last":null}}"#;
    let text = body.replace("private-text", "private-text\u{2028}\u{1f310}");
    for b in text.bytes() {
        c.feed(&[b]);
        assert!(!c.invalid());
        let saved = serde_json::to_string(&c).unwrap();
        assert!(!saved.contains("private") && !saved.contains("FAKE"));
        assert!(saved.len() < 4096);
        c = serde_json::from_str(&saved).unwrap();
    }
    assert_eq!(c.finish(), Some(42));
    for part in [
        &b"\"private\":[1,]}"[..],
        b"\"private\":\"\xff\"}}",
        b"}]\n",
        b"}}{}",
        b"},\"type\":\"compacted\"}",
        b"},\"ordinal\":42}",
        b"\"bad\":null,}}",
    ] {
        let mut c = Compaction::start(header).unwrap();
        c.feed(part);
        assert!(c.finish().is_none());
    }
    assert!(Compaction::start(br#"{"ordinal":42,"type":"event_msg","payload":{"#).is_none());
}
