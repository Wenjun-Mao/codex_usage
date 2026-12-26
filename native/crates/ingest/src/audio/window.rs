//! Decode only windows which can supply a receipt or a missing turn anchor.
//! Include overlap for the largest accepted completion crossing a read boundary.
use super::{
    boundary::{Anchor, Pending},
    receipt::{Fact, has_marker, possible},
};
use crate::{
    checkpoint::Saved,
    inventory::{Source, read_at},
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};

pub(super) const OVERLAP: u64 = 512 * 1024;

// Require full records, a verified old byte boundary and a stable descriptor.
// A record straddling two slices belongs to the slice containing its start.
pub(super) struct Window {
    facts: Vec<(String, Fact, Option<bool>)>,
    last: Anchor,
}

pub(super) fn read(
    s: &Source,
    p: &Saved,
    low: u64,
    end: u64,
    bytes: &mut u64,
    need_anchor: bool,
) -> Result<Window> {
    let mut input = s.open()?;
    let n = p.guards.offset;
    let windows = input.windows(n, bytes)?;
    ensure!(
        end <= n && windows.guards(n) == p.guards,
        "audio prefix changed"
    );
    let start = low.saturating_sub(1);
    let limit = (end + OVERLAP).min(n);
    let block = if p.receipt.is_none() {
        // Decode exactly the authenticated bytes, not a second read. The
        // head and tail may overlap or coincide, but must never leave a gap.
        let mut block = windows.head;
        let tail = windows.tail;
        ensure!(
            low == 0 && end == n && n <= (block.len() + tail.len()) as u64,
            "unguarded audio range"
        );
        let overlap = block.len() + tail.len() - n as usize;
        ensure!(
            block[block.len() - overlap..] == tail[..overlap],
            "audio guards disagree"
        );
        block.extend_from_slice(&tail[overlap..]);
        block
    } else {
        read_at(&mut input, start, limit - start, bytes)?
    };
    s.check(&input)?;
    let mut facts = Vec::new();
    let mut anchor = Anchor::Unknown;
    // A timestamp, even at the end of a file, does not prove that earlier
    // rows are older. Reject a whole block with the same necessary condition
    // as the typed decoder. Include the overlap and JSON unicode escapes.
    if !need_anchor && !has_marker(&block) {
        return Ok(Window {
            facts,
            last: anchor,
        });
    }
    let mut pos = start;
    for row in block.split_inclusive(|c| *c == b'\n') {
        if pos >= end {
            break;
        }
        let complete = row.ends_with(b"\n") || limit == n;
        if pos >= low && complete {
            anchor.observe(row, true);
            if possible(row)
                && let Some((turn, fact)) = Fact::read(row, &p.session)
            {
                let matched = anchor.matches(&turn);
                facts.push((turn, fact, matched));
            }
        } else if !complete || pos + row.len() as u64 > low + OVERLAP {
            // Inspect both ends of a split row. Short left fragments will
            // be read in full by the preceding window, including its overlap.
            anchor.observe(row, false);
        }
        pos += row.len() as u64;
    }
    Ok(Window {
        facts,
        last: anchor,
    })
}

fn project(
    db: &Connection,
    generation: i64,
    owner: &str,
    turn: &str,
    opaque: &str,
) -> Result<Option<i64>> {
    let project = db
        .prepare_cached(
            "SELECT min(c.project_id),min(p.project_key),min(p.label)
         FROM ledger_usage_events u JOIN ledger_contexts c USING(context_id)
         JOIN ledger_projects p ON p.project_id=c.project_id
         JOIN ledger_generations g USING(generation_id)
         WHERE g.status='trusted' AND u.generation_id=? AND u.task_id=? AND u.turn_id=?
         HAVING min(c.project_id)=max(c.project_id)",
        )?
        .query_row(params![generation, owner, turn], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .optional()?;
    match project {
        Some((_, key, label)) if key == owner || label == owner => {
            Ok(Some(super::direct_project(db, super::unassigned(opaque))?))
        }
        _ => Ok(project.map(|(id, _, _)| id)),
    }
}

impl Window {
    pub(super) fn publish(
        self,
        db: &Connection,
        id: i64,
        session: &str,
        low: u64,
        pending: Vec<Pending>,
        partial: &mut bool,
    ) -> Result<(bool, Vec<Pending>)> {
        let mut changed = false;
        let mut next = Vec::new();
        for candidate in pending {
            match &self.last {
                // A concurrent foreground append can introduce a second
                // project for this turn between two committed windows.
                Anchor::Open(turn)
                    if candidate.matches(turn)
                        && project(db, id, session, turn, &candidate.fact.owner)?
                            == Some(candidate.project) =>
                {
                    changed |= candidate.fact.write(db, id, candidate.project)?;
                }
                Anchor::Unknown if low > 0 => next.push(candidate),
                _ => *partial = true,
            }
        }
        for (turn, fact, active) in self.facts {
            let Some(project_id) = project(db, id, session, &turn, &fact.owner)? else {
                *partial = true;
                continue;
            };
            match active {
                Some(true) => changed |= fact.write(db, id, project_id)?,
                None if low > 0 && next.len() < 256 => {
                    next.push(Pending::new(&turn, fact, project_id))
                }
                _ => *partial = true,
            }
        }
        Ok((changed, next))
    }
}
