use super::{Tables, object};
use anyhow::{Result, ensure};
use serde::{Deserializer, de};
use std::collections::HashSet;

pub(crate) const REASON: &str = "paginated_history_opening_counter_unavailable";
pub(crate) const LIMIT: usize = 65_536;

// Absent means legacy/no gaps. Bound the list while streaming, including on
// the offline reader which does not have the private transport's byte cap.
pub(super) fn present<'de, D: Deserializer<'de>>(input: D) -> Result<Vec<i64>, D::Error> {
    struct Ids;
    impl<'de> de::Visitor<'de> for Ids {
        type Value = Vec<i64>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a nonempty list of opening gap generation IDs")
        }

        fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut ids = Vec::new();
            while let Some(id) = seq.next_element()? {
                if ids.len() == LIMIT {
                    return Err(de::Error::custom("too many opening gaps"));
                }
                ids.push(id);
            }
            if ids.is_empty() {
                return Err(de::Error::custom("empty opening gaps"));
            }
            Ok(ids)
        }
    }
    input.deserialize_seq(Ids)
}

// Resolve before the merger can classify a peer as overlapping. An ID from
// the local snapshot or a different peer is never evidence for this peer.
pub(super) fn peer_tables<'de, D: Deserializer<'de>>(input: D) -> Result<Tables, D::Error> {
    let tables: Tables = object(input)?;
    tables.check_openings().map_err(de::Error::custom)?;
    Ok(tables)
}

impl Tables {
    pub(crate) fn check_openings(&self) -> Result<()> {
        let ids = &self.opening_gap_generations_v1;
        if ids.is_empty() {
            return Ok(());
        }
        let gaps: HashSet<_> = ids.iter().copied().collect();
        ensure!(
            ids.len() <= LIMIT && gaps.len() == ids.len() && ids.iter().all(|id| *id > 0),
            "invalid opening gaps"
        );
        let mut sources = HashSet::new();
        for s in &self.source {
            ensure!(sources.insert(s.0), "duplicate host source");
        }
        let mut generations = HashSet::new();
        let mut trusted = HashSet::new();
        for g in &self.generation {
            ensure!(generations.insert(g.0), "duplicate host generation");
            if g.2 == "trusted" {
                ensure!(trusted.insert(g.1), "ambiguous trusted source");
            }
            if gaps.contains(&g.0) {
                ensure!(
                    g.2 == "trusted" && g.1 > 0 && sources.contains(&g.1),
                    "invalid opening gap reference"
                );
            }
        }
        ensure!(gaps.is_subset(&generations), "missing opening generation");
        Ok(())
    }
}
