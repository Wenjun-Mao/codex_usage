"""Bounded process-local replay checkpoints for exact account cost prefixes."""
from array import array
from bisect import bisect_left
from dataclasses import dataclass
import json
from math import floor, isfinite
from uuid import uuid4

from codex_usage.allowance_cost_pace import CostPrefix
from codex_usage.ledger_snapshot_identity import snapshot_file


# One timeline, three packed scalars per event. Do not retain Python event
# graphs, source identities, or arbitrarily large integer prefixes.
MAX_EVENTS = 800_000


@dataclass(frozen=True, slots=True)
class PublishedCosts:
    identity: tuple
    marker: str
    prefix: CostPrefix


_published: PublishedCosts | None = None


def _identity(snapshot, path, dependency, report_revision):
    source = snapshot_file(snapshot)
    if source is None or dependency is None or not source.matches(path):
        return None
    return source, dependency[0], report_revision


def read_publication(snapshot, pricing_revision):
    # The writer saves the marker in the row that was already atomically
    # replaced when consuming usage dirtiness. An older collector also
    # replaces that row, but has no marker. Ambiguous coverage rows fail shut.
    rows = snapshot.execute("""select report_json from allowance_report_cache
        where substr(pricing_revision,1,?)=? and substr(pricing_revision,-11)=':pace-state'
        limit 2""", (len(pricing_revision) + 1, pricing_revision + ":")).fetchall()
    if len(rows) != 1:
        return {}
    try:
        result = json.loads(rows[0][0])
    except (ValueError, TypeError):
        return {}
    return result if isinstance(result, dict) else {}


def _replay_cutoff(dirty):
    # Replay the whole affected UTC hour, including every event tied at the
    # first changed timestamp. Near extreme dates, avoid mapping an integer
    # microsecond boundary through a float at all.
    start = dirty[0]
    if not isfinite(start) or abs(start) >= 2**32 - 3600:
        return None
    return floor((start - 1) / 3600) * 3600


def prepare_costs(snapshot, path, dependency, pricing_revision, report_revision,
                  price_missing, *, trust_prices, verified_publication, usage_dirty):
    identity = _identity(snapshot, path, dependency, report_revision)
    previous = _published
    cutoff = None
    if (verified_publication is not None and identity is not None and previous is not None
            and previous.identity == identity
            and verified_publication == previous.marker):
        if usage_dirty is None:
            return previous.prefix, [], previous, False
        cutoff = _replay_cutoff(usage_dirty)

    start_us = None if cutoff is None else cutoff * 1_000_000
    pending = price_missing(snapshot, pricing_revision, trust_cache=trust_prices, start_us=start_us)
    overrides = {row[0]: row[2:] for row in pending}
    bounds = "and e.timestamp_us >= ?" if start_us is not None else ""
    params = (pricing_revision,) if start_us is None else (pricing_revision, start_us)
    rows = snapshot.execute(f"""
        select e.timestamp_us, c.total_usd, c.unpriced_tokens, e.event_id
        from ledger_usage_events e
        join ledger_generations g using(generation_id)
        join ledger_sources s using(source_id)
        left join allowance_event_costs c on c.event_id=e.event_id and c.pricing_revision=?
        where g.status='trusted' {bounds}
        order by e.timestamp_us, s.source_key, e.source_record_index
    """, params)
    if cutoff is None:
        times, costs, unpriced = array("d"), array("d", [0.0]), array("q", [0])
    else:
        prefix = previous.prefix
        length = bisect_left(prefix.times, cutoff)
        times, costs, unpriced = prefix.times[:length], prefix.costs[:length + 1], prefix.unpriced[:length + 1]
    cost, unknown = costs[-1], unpriced[-1]
    for stamp_us, cached_cost, cached_unknown, event_id in rows:
        event_cost, event_unknown = overrides.get(event_id, (cached_cost, cached_unknown))
        times.append(stamp_us / 1_000_000)
        cost = cost + event_cost
        unknown = unknown + event_unknown
        costs.append(cost)
        try:
            unpriced.append(unknown)
        except OverflowError:
            unpriced = [*unpriced, unknown]

    prefix = CostPrefix(times, costs, unpriced)
    publication = None
    if identity is not None and len(times) <= MAX_EVENTS and isinstance(unpriced, array):
        publication = PublishedCosts(identity, uuid4().hex, prefix)
    return prefix, pending, publication, cutoff is None


def remember(publication):
    # Called after commit. A concurrent publisher can win the SQLite race
    # before this assignment, in which case the next marker check will miss.
    global _published
    if publication is None or publication.identity[0].matches():
        _published = publication
