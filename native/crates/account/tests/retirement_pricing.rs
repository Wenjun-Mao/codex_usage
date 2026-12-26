//! Effective-date examples from the historical pricing regressions. Load the
//! real bundled book, but never derive its expected prices from that book.
use chrono::TimeZone;
use rusqlite::Connection;
use usage_account::{Charge, price_book};

type Rate = [f64; 4]; // ordinary, cache read, cache write, output
type Tokens = [i64; 6];

fn midnight(month: u32, day: u32) -> i64 {
    chrono::Utc
        .with_ymd_and_hms(2026, month, day, 0, 0, 0)
        .unwrap()
        .timestamp_micros()
}

fn quote(key: &str, time: i64, tokens: Tokens) -> Charge {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("create table ledger_models(model_id integer primary key, model_key text)")
        .unwrap();
    db.execute("insert into ledger_models values (1, ?1)", [key])
        .unwrap();
    let prices = price_book(&db).unwrap();
    let model = prices.model(1).unwrap();
    assert_eq!(model.name, key);
    let result = model.quote(tokens, time);
    assert!(!result.excluded, "{key} at {time}");
    result
}

// Reveal all four rates exactly with binary fractions below the long-context tier.
fn rates(key: &str, time: i64) -> (Option<Rate>, Option<Rate>) {
    let q = quote(key, time, [250_000, 62_500, 62_500, 125_000, 0, 375_000]);
    let scale = |[i, c, w, o]: Rate| [i * 8., c * 16., w * 16., o * 8.];
    (
        q.usd.map(|_| scale(q.usd_parts)),
        q.credits.map(|_| scale(q.credit_parts)),
    )
}

fn close(actual: f64, expected: f64, key: &str) {
    assert!(
        (actual - expected).abs() <= 1e-12,
        "{key}: {actual} != {expected}"
    );
}

fn check(actual: Rate, total: Option<f64>, expected: Rate, key: &str) {
    for (part, want) in actual.into_iter().zip(expected) {
        close(part, want, key);
    }
    close(total.unwrap(), expected.iter().sum(), key);
}

const SHORT: Tokens = [272_000, 72_000, 50_000, 100_000, 0, 372_000];
const LONG: Tokens = [272_001, 72_001, 50_000, 100_000, 0, 372_001];
const LARGE: Tokens = [1_000_000, 250_000, 200_000, 100_000, 0, 1_100_000];

#[test]
fn classic_models_split_cached_inputs_and_fall_back_for_writes() {
    assert_eq!(rates("gpt-5.4-mini", i64::MAX).0.unwrap()[3], 4.5);
    let plain = [1_000_000, 250_000, 0, 100_000, 0, 1_100_000];
    let q = quote("gpt-5.5", i64::MAX, plain);
    assert_eq!(q.usd_parts, [3.75, 0.125, 0., 3.]);
    assert_eq!(q.usd, Some(6.875));
    let writes = quote("gpt-5.5", i64::MAX, LARGE);
    check(writes.usd_parts, writes.usd, [2.75, 0.125, 1., 3.], "5.5");
    for model in ["gpt-5.3", "gpt-5.3-codex"] {
        assert_eq!(rates(model, i64::MAX).0, Some([1.75, 0.175, 1.75, 14.]));
    }
    let q = quote("gpt-5.3-codex", i64::MAX, plain);
    assert_eq!(q.usd, Some(2.75625));
    assert_eq!(q.credit_parts, [32.8125, 1.09375, 0., 35.]);
    assert_eq!(q.credits, Some(68.90625));
}

#[test]
fn unpublished_names_are_neither_priced_nor_included() {
    for key in [
        "gpt-5.6-pro",
        "gpt-5.6-mini",
        "wrapper-gpt-5.6-sol",
        "wrapper-gpt-5.6",
        "unknown-model",
        "in.openai.gpt-5.6-sol",
        "gpt-6",
        "gpt-6-terra",
        "gpt-6.2",
        "gpt-6.3",
        "gpt-6.3-sol",
    ] {
        for time in [midnight(7, 9), i64::MAX] {
            assert_eq!(rates(key, time), (None, None), "{key}");
            for t in [[1_000, 100, 0, 50, 0, 1_050], [10, 0, 0, 0, 0, 10]] {
                let q = quote(key, time, t);
                assert_eq!((q.usd, q.credits), (None, None), "{key}");
            }
        }
    }
}

#[test]
fn regional_rates_change_one_day_earlier_and_never_gain_codex_credits() {
    let launch = midnight(7, 13);
    for (keys, cut, old, new, long_cost, short_cost) in [
        (
            &["openai.gpt-5.6-sol", "us.openai.gpt-5.6-sol"][..],
            midnight(8, 21),
            [5.5, 0.55, 6.875, 33.],
            [4.4, 0.44, 5.5, 22.],
            7.3667011,
            3.16668,
        ),
        (
            &[
                "openai.gpt-5.6-terra",
                "in.openai.gpt-5.6-terra",
                "us.openai.gpt-5.6-terra",
            ],
            midnight(7, 30),
            [2.75, 0.275, 3.4375, 16.5],
            [2.2, 0.22, 2.75, 13.2],
            3.68335055,
            1.80334,
        ),
        (
            &[
                "openai.gpt-5.6-luna",
                "in.openai.gpt-5.6-luna",
                "us.openai.gpt-5.6-luna",
            ],
            midnight(7, 30),
            [1.1, 0.11, 1.375, 6.6],
            [0.22, 0.022, 0.275, 1.32],
            1.47334022,
            0.180334,
        ),
    ] {
        for key in keys {
            assert_eq!(rates(key, launch - 1), (None, None), "{key}");
            for t in [launch, cut - 1] {
                assert_eq!(rates(key, t), (Some(old), None), "{key}");
            }
            for t in [cut, i64::MAX] {
                assert_eq!(rates(key, t), (Some(new), None), "{key}");
            }
            close(quote(key, launch, LONG).usd.unwrap(), long_cost, key);
            close(quote(key, cut, SHORT).usd.unwrap(), short_cost, key);
        }
    }
}

const SOL: Rate = [5., 0.5, 6.25, 30.];
const TERRA: Rate = [2.5, 0.25, 3.125, 15.];
const LUNA: Rate = [1., 0.1, 1.25, 6.];

#[test]
fn preview_api_and_credit_schedules_change_independently() {
    let launch = midnight(6, 26);
    let credit = midnight(7, 9);
    let change = midnight(9, 4);
    for (keys, cut, api, reduced, initial, latest) in [
        (
            &["gpt-5.6-sol", "gpt-5.6"][..],
            midnight(8, 22),
            SOL,
            [4., 0.4, 5., 20.],
            [125., 12.5, 125., 750.],
            [100., 10., 100., 500.],
        ),
        (
            &["gpt-5.6-terra"],
            midnight(7, 31),
            TERRA,
            [2., 0.2, 2.5, 12.],
            [62.5, 6.25, 62.5, 375.],
            [50., 5., 50., 300.],
        ),
        (
            &["gpt-5.6-luna"],
            midnight(7, 31),
            LUNA,
            [0.2, 0.02, 0.25, 1.2],
            [25., 2.5, 25., 150.],
            [5., 0.5, 5., 30.],
        ),
    ] {
        for key in keys {
            assert_eq!(rates(key, launch - 1), (None, None), "{key}");
            for t in [launch, credit - 1] {
                assert_eq!(rates(key, t), (Some(api), None), "{key}");
            }
            for t in [credit, midnight(7, 31).min(cut - 1), cut - 1] {
                assert_eq!(rates(key, t), (Some(api), Some(initial)), "{key}");
            }
            for t in [cut, change - 1] {
                assert_eq!(rates(key, t), (Some(reduced), Some(initial)), "{key}");
            }
            for t in [change, midnight(10, 26), i64::MAX] {
                assert_eq!(rates(key, t), (Some(reduced), Some(latest)), "{key}");
            }
        }
    }
}

#[test]
fn preview_cache_write_surcharge_and_long_context_are_api_only() {
    let launch = midnight(6, 26);
    let credit = midnight(7, 9);
    let base = quote(
        "gpt-5.6-sol",
        launch,
        [272_000, 72_000, 50_000, 10_000, 0, 282_000],
    );
    check(base.usd_parts, base.usd, [0.75, 0.036, 0.3125, 0.3], "sol");
    for (key, api, parts, cost, credits) in [
        (
            "gpt-5.6-sol",
            SOL,
            [1.5, 0.072001, 0.625, 4.5],
            12.75,
            171.875,
        ),
        (
            "gpt-5.6-terra",
            TERRA,
            [0.75, 0.0360005, 0.3125, 2.25],
            6.375,
            85.9375,
        ),
        (
            "gpt-5.6-luna",
            LUNA,
            [0.3, 0.0144002, 0.125, 0.9],
            2.55,
            34.375,
        ),
    ] {
        let small = quote(key, launch, [200_000, 50_000, 40_000, 20_000, 0, 220_000]);
        check(
            small.usd_parts,
            small.usd,
            [0.11 * api[0], 0.05 * api[1], 0.04 * api[2], 0.02 * api[3]],
            key,
        );
        let long = quote(key, launch, LONG);
        check(long.usd_parts, long.usd, parts, key);
        close(quote(key, launch, LARGE).usd.unwrap(), cost, key);
        close(quote(key, credit, LARGE).credits.unwrap(), credits, key);
    }
    for (tokens, parts) in [
        (LONG, [18.75, 0.9000125, 6.25, 75.]),
        (LARGE, [68.75, 3.125, 25., 75.]),
    ] {
        let q = quote("gpt-5.6-sol", credit, tokens);
        check(q.credit_parts, q.credits, parts, "sol");
    }
}

#[test]
fn reduced_whole_request_charges_at_and_one_token_over_the_threshold() {
    for (key, cut, short, long) in [
        (
            "gpt-5.6-sol",
            midnight(8, 22),
            [0.6, 0.0288, 0.25, 2.],
            [1.2, 0.0576008, 0.5, 3.],
        ),
        (
            "gpt-5.6-terra",
            midnight(7, 31),
            [0.3, 0.0144, 0.125, 1.2],
            [0.6, 0.0288004, 0.25, 1.8],
        ),
        (
            "gpt-5.6-luna",
            midnight(7, 31),
            [0.03, 0.00144, 0.0125, 0.12],
            [0.06, 0.00288004, 0.025, 0.18],
        ),
    ] {
        for (tokens, parts) in [(SHORT, short), (LONG, long)] {
            let q = quote(key, cut, tokens);
            check(q.usd_parts, q.usd, parts, key);
        }
    }
}

#[test]
fn launches_accept_exact_names_only_and_leave_predecessors_unchanged() {
    for (name, t, api, credits) in [
        (
            "gpt-6-astra",
            midnight(9, 4),
            [10., 1., 12.5, 50.],
            [250., 25., 250., 1250.],
        ),
        (
            "gpt-6-sol",
            midnight(9, 22),
            [2., 0.2, 2.5, 10.],
            [50., 5., 50., 250.],
        ),
        (
            "gpt-6-luna",
            midnight(9, 22),
            [0.1, 0.01, 0.125, 0.5],
            [2.5, 0.25, 2.5, 12.5],
        ),
        (
            "gpt-6.1-sol",
            midnight(9, 29),
            [2., 0.1, 2.5, 10.],
            [50., 2.5, 50., 250.],
        ),
        (
            "gpt-6.1-terra",
            midnight(10, 26),
            [1., 0.05, 1.25, 5.],
            [25., 1.25, 25., 125.],
        ),
        (
            "gpt-6.2-astra",
            midnight(11, 17),
            [8., 0.4, 10., 40.],
            [200., 10., 200., 1000.],
        ),
        (
            "gpt-6.2-sol",
            midnight(11, 17),
            [2., 0.1, 2.5, 10.],
            [50., 2.5, 50., 250.],
        ),
        (
            "gpt-6.3-astra",
            midnight(12, 11),
            [8., 0.4, 10., 40.],
            [200., 10., 200., 1000.],
        ),
    ] {
        let date = chrono::DateTime::from_timestamp_micros(t)
            .unwrap()
            .date_naive();
        assert_eq!(rates(name, t - 1), (None, None), "{name}");
        for time in [t, midnight(9, 29).max(t), midnight(10, 26).max(t), i64::MAX] {
            for key in [
                name.into(),
                name.to_uppercase(),
                format!("  {}  ", name.to_uppercase()),
            ] {
                assert_eq!(rates(&key, time), (Some(api), Some(credits)), "{key}");
            }
        }
        for other in [format!("{name}-fast"), format!("{name}-{date}")] {
            assert_eq!(rates(&other, i64::MAX), (None, None), "{other}");
        }
    }
}

#[test]
fn sixth_generation_charges_preserve_cached_output_and_write_components() {
    let astra = midnight(9, 4);
    for (tokens, parts) in [
        (SHORT, [1.5, 0.072, 0.625, 5.]),
        (LONG, [3., 0.144002, 1.25, 7.5]),
    ] {
        let q = quote("gpt-6-astra", astra, tokens);
        check(q.usd_parts, q.usd, parts, "astra");
    }
    let q = quote("gpt-6-astra", astra, LONG);
    check(
        q.credit_parts,
        q.credits,
        [37.5, 1.800025, 12.5, 125.],
        "astra",
    );
    let sol = quote(
        "gpt-6-sol",
        midnight(9, 22),
        [1_000_000, 200_000, 300_000, 100_000, 0, 1_100_000],
    );
    check(sol.credit_parts, sol.credits, [25., 1., 15., 25.], "sol");

    for (name, t, short, long) in [
        (
            "gpt-6-sol",
            midnight(9, 22),
            [0.3, 0.0144, 0.125, 1.],
            [0.600004, 0.0288, 0.25, 1.5],
        ),
        (
            "gpt-6-luna",
            midnight(9, 22),
            [0.015, 0.00072, 0.00625, 0.05],
            [0.0300002, 0.00144, 0.0125, 0.075],
        ),
        (
            "gpt-6.1-sol",
            midnight(9, 29),
            [0.3, 0.0072, 0.125, 1.],
            [0.600004, 0.0144, 0.25, 1.5],
        ),
        (
            "gpt-6.1-terra",
            midnight(10, 26),
            [0.15, 0.0036, 0.0625, 0.5],
            [0.300002, 0.0072, 0.125, 0.75],
        ),
    ] {
        for (extra, parts) in [(0, short), (1, long)] {
            let q = quote(
                name,
                t,
                [272_000 + extra, 72_000, 50_000, 100_000, 0, 372_000 + extra],
            );
            check(q.usd_parts, q.usd, parts, name);
            if name == "gpt-6.1-terra" {
                check(
                    q.credit_parts,
                    q.credits,
                    [3.75 + extra as f64 * 0.000025, 0.09, 1.25, 12.5],
                    name,
                );
            } else if name == "gpt-6.1-sol" {
                check(
                    q.credit_parts,
                    q.credits,
                    [7.5 + extra as f64 * 0.00005, 0.18, 2.5, 25.],
                    name,
                );
            }
        }
    }
}

#[test]
fn recent_models_apply_the_premium_once_without_rebilling_reasoning() {
    for (name, t, cached, scale) in [
        ("gpt-6.2-astra", midnight(11, 17), 72_000, 1.),
        ("gpt-6.2-sol", midnight(11, 17), 72_000, 0.25),
        ("gpt-6.3-astra", midnight(12, 11), 200_000, 1.),
    ] {
        for (input, i, o) in [(272_000, 8., 40.), (272_001, 16., 60.), (500_000, 16., 60.)] {
            let q = quote(
                name,
                t,
                [input, cached, 50_000, 10_000, 5_000, input + 10_000],
            );
            let ordinary = (input - cached - 50_000) as f64 / 1e6;
            let reads = cached as f64 / 1e6;
            let api = [ordinary * i, reads * i / 20., 0.05 * i * 1.25, 0.01 * o];
            let credits = [ordinary * 200., reads * 10., 10., 10.];
            check(q.usd_parts, q.usd, api.map(|v| v * scale), name);
            check(q.credit_parts, q.credits, credits.map(|v| v * scale), name);
        }
    }
}
