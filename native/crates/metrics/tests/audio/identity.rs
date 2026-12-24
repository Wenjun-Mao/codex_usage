use super::*;

#[path = "consistency.rs"]
mod consistency;

const PENDING: Event = Event {
    outcome: "attempted",
    wav: None,
    ..CLIP
};
const LOOKUP: Event = Event {
    kind: "lookup",
    generation: 2,
    call: 2,
    project: 2,
    at: AT + 86_400_000_000,
    requested: None,
    elapsed: Some(999),
    ..CLIP
};

fn selection<'a>(keys: &'a [String], at: i64) -> Result<Filter<'a>> {
    Ok(Filter {
        projects: keys,
        start_us: Some(at),
        end_us: Some(at + 1),
        ..filter()?
    })
}

#[test]
fn lookup_settles_only_the_original_day_and_direct_project() -> Result<()> {
    let (db, _dir) = setup(&[
        LOOKUP,
        PENDING,
        Event {
            generation: 3,
            ..LOOKUP
        },
        Event {
            call: 3,
            at: LOOKUP.at + 1,
            ..LOOKUP
        },
    ])?;
    let (_, p) = audio(&db, &selection(&["a".into()], AT)?)?;
    let s = &p["summary"];
    assert_eq!(s["operation_count"], 1);
    assert_eq!(s["output_count"], 1);
    assert_eq!(s["requested_ms"], 2400);
    assert_eq!(s["elapsed_ms"], 7676);
    assert_eq!(s["estimate"]["output_tokens"], 48);
    for (key, at) in [
        ("alias", AT),
        ("new", AT),
        ("b", AT),
        ("a", AT - 1),
        ("b", LOOKUP.at),
    ] {
        let (html, p) = audio(&db, &selection(&[key.into()], at)?)?;
        assert!(html.is_empty());
        assert_eq!(p["projects"], json!([]));
    }
    let unbounded = Filter {
        start_us: None,
        end_us: None,
        ..filter()?
    };
    assert_eq!(audio(&db, &unbounded)?.1, p);
    Ok(())
}

#[test]
fn no_standalone_or_unrelated_lookups_and_no_revival_of_failures() -> Result<()> {
    let (db, _dir) = setup(&[
        Event {
            call: 20,
            at: AT,
            allow: false,
            ..LOOKUP
        },
        Event {
            call: 21,
            at: AT - 1,
            ..LOOKUP
        },
        Event {
            call: 22,
            owner: 2,
            ..LOOKUP
        },
        Event {
            call: 23,
            receipt: 2,
            ..LOOKUP
        },
        Event {
            call: 24,
            receipt: 3,
            ..LOOKUP
        },
        Event {
            call: 25,
            generation: 4,
            ..LOOKUP
        },
        Event {
            call: 26,
            outcome: "failed",
            ..LOOKUP
        },
    ])?;
    assert!(audio(&db, &filter()?)?.0.is_empty());
    insert(
        &db,
        &[
            PENDING,
            Event {
                call: 2,
                receipt: 2,
                outcome: "failed",
                ..PENDING
            },
            Event {
                call: 3,
                receipt: 3,
                outcome: "unverified",
                ..PENDING
            },
            Event {
                call: 4,
                receipt: 0,
                ..PENDING
            },
            Event {
                call: 5,
                receipt: 0,
                ..PENDING
            },
            Event {
                call: 5,
                receipt: 0,
                generation: 3,
                ..PENDING
            },
        ],
    )?;
    let (html, p) = audio(&db, &filter()?)?;
    let s = &p["summary"];
    assert_eq!(s["operation_count"], 5);
    assert_eq!(s["attempted_count"], 3);
    assert_eq!(s["failed_count"], 1);
    assert_eq!(s["unverified_count"], 1);
    assert_eq!(s["output_count"], 0);
    assert_eq!(s["requested_count"], 0);
    assert_eq!(s["unpriced_output_count"], 0);
    assert!(s["estimate"].is_null());
    assert!(html.contains("1 failed") && html.contains("1 unverified"));
    insert(&db, &[Event { call: 27, ..LOOKUP }])?;
    assert_eq!(
        audio(&db, &filter()?)?.1["summary"]["estimate"]["output_tokens"],
        48
    );
    Ok(())
}

#[test]
fn a_failed_copy_cannot_be_revived_by_a_pending_copy_and_lookup() -> Result<()> {
    let failed = Event {
        outcome: "failed",
        ..PENDING
    };
    for (first, second) in [(failed, PENDING), (PENDING, failed)] {
        let (db, _dir) = setup(&[
            first,
            Event {
                generation: 3,
                ..second
            },
            LOOKUP,
        ])?;
        let (_, p) = audio(&db, &filter()?)?;
        assert_eq!(p["summary"]["failed_count"], 1);
        assert_eq!(p["summary"]["output_count"], 0);
        assert!(p["summary"]["estimate"].is_null());
    }
    Ok(())
}

#[test]
fn veto_is_sticky_across_copies_retries_and_contributing_lookups() -> Result<()> {
    for veto in [
        Event {
            generation: 3,
            allow: false,
            ..PENDING
        },
        Event {
            generation: 3,
            allow: false,
            ..LOOKUP
        },
        Event {
            call: 8,
            allow: false,
            ..LOOKUP
        },
        Event {
            call: 8,
            allow: false,
            ..CLIP
        },
    ] {
        let (db, _dir) = setup(&[PENDING, LOOKUP, veto])?;
        let (_, p) = audio(&db, &filter()?)?;
        let s = &p["summary"];
        assert_eq!(s["operation_count"], 1);
        assert_eq!(s["output_count"], 1);
        assert_eq!(s["unpriced_output_count"], 1);
        assert!(s["estimate"].is_null());
    }
    Ok(())
}

#[test]
fn direct_replays_and_copies_never_move_a_clip_or_multiply_its_price() -> Result<()> {
    let replay = Event {
        project: 2,
        generation: 2,
        at: AT + 1,
        ..CLIP
    };
    let (db, _dir) = setup(&[
        replay,
        Event {
            call: 9,
            owner: 2,
            ..replay
        },
        CLIP,
        Event {
            generation: 4,
            wav: Some(456),
            allow: false,
            ..CLIP
        },
        Event {
            generation: 3,
            call: 2,
            receipt: 2,
            ..CLIP
        },
    ])?;
    let (_, p) = audio(&db, &filter()?)?;
    let s = &p["summary"];
    assert_eq!(s["operation_count"], 2);
    assert_eq!(s["output_count"], 2);
    assert_eq!(s["estimate"]["output_tokens"], 96);
    assert_eq!(p["projects"].as_array().unwrap().len(), 1);
    assert!(audio(&db, &selection(&[], AT + 1)?)?.0.is_empty());
    assert_eq!(audio(&db, &selection(&[], AT)?)?.1, p);
    Ok(())
}

#[test]
fn conflicting_proof_is_not_a_clip_and_ambiguous_duration_is_not_priced() -> Result<()> {
    for other in [
        Event {
            generation: 2,
            receipt: 2,
            ..CLIP
        },
        Event {
            generation: 2,
            wav: Some(456),
            ..CLIP
        },
        Event {
            call: 2,
            wav: Some(456),
            ..CLIP
        },
    ] {
        let (db, _dir) = setup(&[CLIP, other])?;
        let (_, p) = audio(&db, &filter()?)?;
        assert_eq!(p["summary"]["unverified_count"], 1);
        assert_eq!(p["summary"]["output_count"], 0);
        assert!(p["summary"]["estimate"].is_null());
    }
    let (db, _dir) = setup(&[
        CLIP,
        Event {
            call: 2,
            requested: Some(3000),
            ..CLIP
        },
    ])?;
    let (_, p) = audio(&db, &filter()?)?;
    assert_eq!(p["summary"]["unpriced_output_count"], 1);
    assert_eq!(p["summary"]["requested_count"], 0);
    assert!(p["summary"]["estimate"].is_null());
    Ok(())
}

#[test]
fn many_retries_and_late_lookups_are_order_independent() -> Result<()> {
    let (db, _dir) = setup(&[PENDING, LOOKUP])?;
    let expected = audio(&db, &filter()?)?;
    let tx = db.unchecked_transaction()?;
    for start in [100, 2100] {
        let retries = (start..start + 2000)
            .flat_map(|n| {
                [
                    Event {
                        call: 2 * n,
                        at: AT + n,
                        project: 2,
                        ..PENDING
                    },
                    Event {
                        call: 2 * n + 1,
                        at: LOOKUP.at + n,
                        ..LOOKUP
                    },
                ]
            })
            .collect::<Vec<_>>();
        insert(&tx, &retries)?;
        assert_eq!(audio(&tx, &filter()?)?, expected);
    }
    tx.execute_batch("PRAGMA reverse_unordered_selects=ON")?;
    assert_eq!(audio(&tx, &filter()?)?, expected);
    insert(
        &tx,
        &[Event {
            call: 9000,
            allow: false,
            ..LOOKUP
        }],
    )?;
    let (_, p) = audio(&tx, &filter()?)?;
    assert_eq!(p["summary"]["output_count"], 1);
    assert_eq!(p["summary"]["unpriced_output_count"], 1);
    tx.rollback()?;
    Ok(())
}

#[test]
fn contradictory_copies_are_not_rescued_by_a_clean_replay() -> Result<()> {
    let (db, _dir) = setup(&[
        CLIP,
        Event {
            generation: 2,
            wav: Some(456),
            ..CLIP
        },
        Event { call: 2, ..CLIP },
    ])?;
    let expected = audio(&db, &filter()?)?;
    assert_eq!(expected.1["summary"]["operation_count"], 1);
    assert_eq!(expected.1["summary"]["unverified_count"], 1);
    assert!(expected.1["summary"]["estimate"].is_null());
    db.execute_batch("PRAGMA reverse_unordered_selects=ON")?;
    assert_eq!(audio(&db, &filter()?)?, expected);
    Ok(())
}
