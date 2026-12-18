use usage_query::{BreakdownCell, Totals};

#[test]
fn appearance_follows_the_earliest_nonempty_cell_without_reordering_sums() {
    let mut stack = BreakdownCell::default();
    let contribution = |first_seen, usd| BreakdownCell {
        first_seen,
        total: Totals {
            responses: 1,
            usd,
            ..Totals::default()
        },
    };
    // Key order differs from source order. Reordering the additions to
    // follow source order would change the low bits of this sum.
    stack.merge(&contribution(55_000, 1e16));
    stack.merge(&contribution(9_000, 1.));
    stack.merge(&BreakdownCell::default());
    assert_eq!(stack.first_seen, 9_000);
    stack.merge(&contribution(0, 1.));
    assert_eq!(stack.first_seen, 0);
    assert_eq!(stack.total.responses, 3);
    assert_eq!(stack.total.usd.to_bits(), 1e16_f64.to_bits());
    assert_ne!(stack.total.usd.to_bits(), (1. + 1. + 1e16_f64).to_bits());
    assert!(
        serde_json::to_value(&stack.total)
            .unwrap()
            .get("first_seen")
            .is_none()
    );
}
