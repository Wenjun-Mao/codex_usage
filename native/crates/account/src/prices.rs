use crate::calendar;
use crate::db::{Db, Row};
use anyhow::Result;
use rustc_hash::FxHashMap;
use serde::Deserialize;

#[derive(Deserialize)]
struct Contract {
    review: String,
    free: i64,
    api: Vec<Entry>,
    credits: Vec<Entry>,
}

#[derive(Deserialize, Clone)]
struct Entry {
    at: i64,
    models: Vec<String>,
    rate: [f64; 4],
    tier: Option<(i64, f64, f64, f64)>,
}

// The rate book is ASCII. These are all non-ASCII characters whose Python
// casefold is entirely ASCII; other characters must not match by lookalike.
fn pricing_key(name: &str) -> String {
    let name = name.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'));
    let mut key = String::with_capacity(name.len());
    for c in name.chars() {
        match c {
            '\u{df}' | '\u{1e9e}' => key.push_str("ss"),
            '\u{17f}' => key.push('s'),
            '\u{212a}' => key.push('k'),
            '\u{fb00}' => key.push_str("ff"),
            '\u{fb01}' => key.push_str("fi"),
            '\u{fb02}' => key.push_str("fl"),
            '\u{fb03}' => key.push_str("ffi"),
            '\u{fb04}' => key.push_str("ffl"),
            '\u{fb05}' | '\u{fb06}' => key.push_str("st"),
            _ => key.push(c.to_ascii_lowercase()),
        }
    }
    key
}

impl Contract {
    fn for_model(&self, name: &str) -> Model {
        let key = pricing_key(name);
        let entries = |table: &[Entry]| {
            let mut result: Vec<_> = table
                .iter()
                .filter(|e| e.models.contains(&key))
                .cloned()
                .collect();
            result.sort_by_key(|e| e.at);
            result
        };
        Model {
            name: name.to_owned(),
            free: (key == self.review).then_some(self.free),
            api: entries(&self.api),
            credits: entries(&self.credits),
        }
    }
}

pub struct Model {
    pub name: String,
    free: Option<i64>,
    api: Vec<Entry>,
    credits: Vec<Entry>,
}

fn at(rows: &[Entry], time: i64) -> Option<&Entry> {
    let n = rows.partition_point(|e| e.at <= time);
    n.checked_sub(1).map(|i| &rows[i])
}

type Tokens = [i64; 6];

fn usage(row: &Row, base: usize) -> Result<Tokens> {
    Ok([
        row.int(base)?,
        row.int(base + 1)?,
        row.int(base + 2)?,
        row.int(base + 3)?,
        row.int(base + 4)?,
        row.int(base + 5)?,
    ])
}

fn millions(tokens: i64) -> f64 {
    if tokens.unsigned_abs() <= 1 << 53 {
        tokens as f64 / 1e6
    } else {
        large_millions(tokens)
    }
}

// Round the exact decimal ratio once, like Python integer true division.
// Casting a large counter to f64 before division would lose low bits.
#[cold]
fn large_millions(tokens: i64) -> f64 {
    format!("{tokens}e-6")
        .parse()
        .expect("finite i64 scaled by 1e-6")
}

fn components(t: Tokens, entry: &Entry, credits: bool) -> ([f64; 4], Option<f64>) {
    let [input, cached, write, output, _, _] = t;
    let [mut i, mut c, mut w, mut o] = entry.rate;
    if !credits
        && let Some((threshold, a, b, d)) = entry.tier
        && input > threshold
    {
        i *= a;
        c *= b;
        w *= a;
        o *= d;
    }
    let ordinary = millions((input - cached).saturating_sub(write).max(0)) * i;
    let cache = millions(cached) * c;
    let writes = millions(write) * if credits { i } else { w };
    let out = millions(output) * o;
    // Only replace read pricing. Inclusive input, context tier, writes and
    // output stay fixed. Do not infer a saving from contradictory counters.
    let discount = (!credits
        && cached >= 0
        && write >= 0
        && input >= cached
        && input - cached >= write
        && i >= c)
        .then(|| millions(cached) * (i - c));
    ([ordinary, cache, writes, out], discount)
}

fn amount([ordinary, cache, writes, out]: [f64; 4], credits: bool) -> f64 {
    if credits {
        ordinary + writes + cache + out
    } else {
        ordinary + cache + writes + out
    }
}

fn price(t: Tokens, entry: &Entry, credits: bool) -> f64 {
    amount(components(t, entry, credits).0, credits)
}

#[derive(Debug, Clone, Copy)]
pub struct Charge {
    pub read_discount: Option<f64>,
    pub usd_parts: [f64; 4],
    pub credit_parts: [f64; 4],
    pub usd: Option<f64>,
    pub credits: Option<f64>,
    pub excluded: bool,
}

impl Model {
    pub fn quote(&self, t: Tokens, time: i64) -> Charge {
        let api = at(&self.api, time).map(|e| components(t, e, false));
        let cr = at(&self.credits, time).map(|e| components(t, e, true).0);
        let usd = api.map(|(c, _)| amount(c, false));
        Charge {
            read_discount: api.and_then(|(_, d)| d),
            usd_parts: api.unwrap_or_default().0,
            credit_parts: cr.unwrap_or_default(),
            usd,
            credits: cr.map(|c| amount(c, true)),
            excluded: usd.is_none() && self.free.is_some_and(|when| when <= time),
        }
    }
}

pub struct Prices(FxHashMap<i64, Model>);

impl Prices {
    pub(crate) fn load(db: &Db) -> Result<Self> {
        let contract: Contract = serde_json::from_slice(include_bytes!("../data/rates.json"))?;
        let mut rows = FxHashMap::default();
        db.each("select model_id,model_key from ledger_models", |r| {
            rows.insert(r.int(0)?, contract.for_model(r.text(1)?));
            Ok(())
        })?;
        Ok(Self(rows))
    }

    pub fn model(&self, key: i64) -> Result<&Model> {
        self.0
            .get(&key)
            .ok_or_else(|| anyhow::anyhow!("unknown model id"))
    }

    pub(crate) fn fill(&self, db: &Db, scratch: &mut Scratch) -> Result<()> {
        #[cfg(feature = "work-counters")]
        crate::work::record(|c| c.price_scans += 1);
        // Sort compact priced events, never an SQL temp table containing
        // token rows or project text. Source rank preserves BINARY tie order.
        let mut ranks = FxHashMap::default();
        db.each(
            "select g.generation_id from ledger_generations g join ledger_sources s
            using(source_id) where g.status='trusted' order by s.source_key",
            |r| {
                ranks.insert(r.int(0)?, ranks.len());
                Ok(())
            },
        )?;
        let events = &mut scratch.events;
        events.clear();
        scratch.prefix.0.clear();
        db.each(
            "select generation_id,source_record_index,timestamp_us,model_id,
            input_tokens,cached_input_tokens,cache_write_input_tokens,output_tokens,
            reasoning_output_tokens,total_tokens,timestamp from ledger_usage_events not indexed",
            |r| {
                let Some(&rank) = ranks.get(&r.int(0)?) else {
                    return Ok(());
                };
                let model = self.model(r.int(3)?)?;
                let stamp = r.int(2)?;
                let at_us = calendar::micros(r.text(10)?)?;
                let (usd, unknown) = if model.free.is_some_and(|x| at_us >= x) {
                    (0.0, 0)
                } else if let Some(e) = at(&model.api, at_us) {
                    (price(usage(&r, 4)?, e, false), 0)
                } else {
                    (0.0, r.int(9)?)
                };
                events.push(((stamp, rank, r.int(1)?), usd, unknown));
                Ok(())
            },
        )?;
        events.sort_unstable_by_key(|x| x.0);
        let (mut cost, mut unknown) = (0.0, 0);
        scratch
            .prefix
            .0
            .extend(events.drain(..).map(|((us, _, _), usd, u)| {
                cost += usd;
                unknown += u;
                (calendar::seconds(us), cost, unknown)
            }));
        Ok(())
    }
}

#[derive(Default)]
pub struct Prefix(pub Vec<(f64, f64, i64)>);

type Event = ((i64, usize, i64), f64, i64);

#[derive(Default)]
pub struct Scratch {
    events: Vec<Event>,
    pub prefix: Prefix,
}

impl Scratch {
    // Never retain an oversized working set across requests.
    pub fn reusable(&self) -> bool {
        self.events.capacity() * size_of::<Event>()
            + self.prefix.0.capacity() * size_of::<(f64, f64, i64)>()
            <= 80 * 1024 * 1024
    }
}

impl Prefix {
    pub fn through(&self, t: f64) -> (f64, i64) {
        let i = self.0.partition_point(|x| x.0 <= t);
        if i == 0 {
            (0.0, 0)
        } else {
            let (_, c, u) = self.0[i - 1];
            (c, u)
        }
    }
    pub fn period(&self, start: f64, end: f64) -> (f64, i64) {
        let (a, u) = self.through(start);
        let (b, v) = self.through(end);
        (b - a, v - u)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pricing_uses_python_strip_and_ascii_target_casefold() -> Result<()> {
        let contract: Contract = serde_json::from_str(crate::RATES)?;
        assert!(contract.review.is_ascii());
        assert!(
            contract
                .api
                .iter()
                .chain(&contract.credits)
                .flat_map(|e| &e.models)
                .all(|m| m.is_ascii())
        );
        let name = "\u{1c} GPT-6.2-\u{17f}OL\u{a0}";
        let model = contract.for_model(name);
        assert_eq!(model.name, name);
        let t = [272001, 0, 0, 0, 0, 272001];
        let quote = model.quote(t, i64::MAX);
        assert_eq!(quote.usd, Some(1.088004));
        assert_eq!(quote.credits, Some(13.60005));
        assert_eq!(pricing_key("a\u{fb05}ra"), "astra");
        assert_eq!(
            pricing_key("\u{212a}-\u{df}-\u{1e9e}-\u{fb06}"),
            "k-ss-ss-st"
        );
        // Fullwidth S is compatibility-equivalent, not casefold-equivalent.
        let other = contract.for_model("gpt-6.2-\u{ff33}ol").quote(t, i64::MAX);
        assert_eq!((other.usd, other.credits), (None, None));
        Ok(())
    }

    #[test]
    fn integer_division_rounds_once_for_large_counters() {
        // CPython binary64 results of n / 1_000_000.
        for (n, bits) in [
            ((1_i64 << 53) - 1, 0x4200_c6f7_a0b5_ed8d),
            (1 << 53, 0x4200_c6f7_a0b5_ed8d),
            ((1 << 53) + 1, 0x4200_c6f7_a0b5_ed8e),
            ((1 << 53) + 3, 0x4200_c6f7_a0b5_ed8f),
            ((1 << 56) + 7, 0x4230_c6f7_a0b5_ed8e),
            ((1 << 62) + 511, 0x4290_c6f7_a0b5_ed8e),
            (i64::MAX, 0x42a0_c6f7_a0b5_ed8d),
        ] {
            assert_eq!(millions(n).to_bits(), bits, "{n}");
        }
    }

    #[test]
    fn tier_and_credit_boundary() {
        let entry = Entry {
            at: 1,
            models: vec![],
            rate: [2., 1., 3., 10.],
            tier: Some((272000, 2., 2., 1.5)),
        };
        assert_eq!(price([272000, 0, 0, 0, 0, 0], &entry, false), 0.544);
        assert_eq!(price([272001, 0, 0, 0, 0, 0], &entry, false), 1.088004);
        assert_eq!(price([272001, 0, 0, 0, 0, 0], &entry, true), 0.544002);
        assert_eq!(
            price([10, 5, 5, 0, 0, 0], &entry, false),
            5.0e-6 + 5.0e-6 * 3.0
        );
    }

    #[test]
    fn period_is_open_closed() {
        let p = Prefix(vec![(1., 2., 7), (1., 3., 8), (3., 5., 18)]);
        assert_eq!(p.period(1., 3.), (2., 10));
    }
}
