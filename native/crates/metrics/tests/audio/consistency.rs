use super::*;

const METERED: Event = Event {
    allow: false,
    ..LOOKUP
};

fn original_unpriced(db: &Connection) -> Result<()> {
    let selection = selection(&[], AT)?;
    let expected = audio(db, &selection)?;
    let p = &expected.1;
    assert_eq!(p["projects"][0]["project_key"], "a");
    assert_eq!(p["summary"]["operation_count"], 1);
    assert_eq!(p["summary"]["output_count"], 1);
    assert_eq!(p["summary"]["unpriced_output_count"], 1);
    assert_eq!(p["summary"]["elapsed_ms"], CLIP.elapsed.unwrap());
    assert_eq!(p["summary"]["requested_ms"], CLIP.requested.unwrap());
    assert!(p["summary"]["estimate"].is_null());
    assert!(!expected.0.contains('$'));
    db.execute_batch("PRAGMA reverse_unordered_selects=ON")?;
    assert_eq!(audio(db, &selection)?, expected);
    Ok(())
}

#[test]
fn metered_retrieval_vetoes_a_direct_completion_even_after_clean_replays() -> Result<()> {
    let (db, _dir) = setup(&[CLIP, METERED])?;
    original_unpriced(&db)?;
    insert(
        &db,
        &[
            Event {
                generation: 3,
                ..LOOKUP
            },
            Event {
                call: 3,
                at: LOOKUP.at + 1,
                ..LOOKUP
            },
            Event {
                call: 4,
                at: LOOKUP.at + 2,
                ..CLIP
            },
        ],
    )?;
    original_unpriced(&db)?;
    assert!(audio(&db, &selection(&[], LOOKUP.at)?)?.0.is_empty());
    Ok(())
}

#[test]
fn repeated_evidence_cannot_hide_a_late_veto_or_reprice_a_submission() -> Result<()> {
    for first in [CLIP, PENDING] {
        let (db, _dir) = setup(&[
            first,
            Event {
                call: 3,
                at: AT + 1,
                ..LOOKUP
            },
            Event {
                generation: 3,
                at: AT - 1,
                ..LOOKUP
            },
            METERED,
        ])?;
        original_unpriced(&db)?;
    }
    let (db, _dir) = setup(&[
        Event {
            allow: false,
            ..CLIP
        },
        Event {
            generation: 2,
            ..CLIP
        },
        Event { call: 3, ..CLIP },
        LOOKUP,
    ])?;
    original_unpriced(&db)
}

#[test]
fn conflicted_call_cannot_clear_metered_receipt_evidence() -> Result<()> {
    let (db, _dir) = setup(&[
        Event {
            allow: false,
            ..CLIP
        },
        Event {
            generation: 2,
            receipt: 2,
            ..CLIP
        },
        Event { call: 3, ..CLIP },
        Event {
            call: 4,
            receipt: 4,
            ..CLIP
        },
    ])?;
    let expected = audio(&db, &filter()?)?;
    let summary = &expected.1["summary"];
    assert_eq!(summary["unverified_count"], 1);
    assert_eq!(summary["output_count"], 2);
    assert_eq!(summary["unpriced_output_count"], 1);
    assert_eq!(summary["estimate"]["output_count"], 1);
    assert_eq!(summary["estimate"]["output_tokens"], 48);
    db.execute_batch("PRAGMA reverse_unordered_selects=ON")?;
    assert_eq!(audio(&db, &filter()?)?, expected);
    Ok(())
}

#[test]
fn veto_requires_a_later_matching_trusted_retrieval() -> Result<()> {
    let (db, _dir) = setup(&[CLIP])?;
    let expected = audio(&db, &filter()?)?;
    insert(
        &db,
        &[
            Event {
                owner: 2,
                ..METERED
            },
            Event {
                call: 3,
                receipt: 2,
                ..METERED
            },
            Event {
                call: 4,
                at: AT - 1,
                ..METERED
            },
            Event {
                call: 5,
                generation: 4,
                ..METERED
            },
            Event {
                call: 6,
                outcome: "failed",
                wav: None,
                ..METERED
            },
            Event { call: 7, ..LOOKUP },
        ],
    )?;
    assert_eq!(audio(&db, &filter()?)?, expected);
    Ok(())
}

#[test]
fn equal_time_project_conflicts_survive_fleet_projection_and_shared_keys() -> Result<()> {
    let (db, _dir) = setup(&[
        CLIP,
        Event {
            generation: 2,
            project: 2,
            ..CLIP
        },
    ])?;
    let projected_a = format!("remote-project:{}", sha("a"));
    let projected_b = format!("remote-project:{}", sha("b"));
    assert!(projected_b < projected_a); // Projection reverses raw lexical order.
    let expected = audio(&db, &filter()?)?;
    let group = &expected.1["projects"][0];
    assert_eq!(group["label"], "Unassigned");
    let opaque = group["project_key"].as_str().unwrap();
    assert_eq!(opaque.len(), 64);
    assert_eq!(group["summary"]["output_count"], 1);
    assert_eq!(group["summary"]["estimate"]["output_tokens"], 48);
    for (a, b) in [
        (projected_a.as_str(), projected_b.as_str()),
        ("a", projected_b.as_str()),
        (projected_a.as_str(), "b"),
        ("a", "b"),
    ] {
        db.execute(
            "UPDATE ledger_projects SET project_key=CASE project_id WHEN 1 THEN ? ELSE ? END",
            [a, b],
        )?;
        for reverse in ["ON", "OFF"] {
            db.pragma_update(None, "reverse_unordered_selects", reverse)?;
            assert_eq!(audio(&db, &filter()?)?, expected);
            assert_eq!(audio(&db, &selection(&[opaque.into()], AT)?)?, expected);
            assert!(
                audio(&db, &selection(&[a.into(), b.into()], AT)?)?
                    .0
                    .is_empty()
            );
        }
    }
    // A strictly earlier original resolves even an existing conflicting tie.
    insert(
        &db,
        &[Event {
            generation: 3,
            at: AT - 1,
            ..CLIP
        }],
    )?;
    let (_, p) = audio(&db, &filter()?)?;
    assert_eq!(p["projects"][0]["project_key"], "a");
    db.execute_batch("PRAGMA reverse_unordered_selects=ON")?;
    assert_eq!(audio(&db, &filter()?)?.1, p);
    Ok(())
}
