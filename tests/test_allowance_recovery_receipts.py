"""A later append or repair cannot hide an earlier unobserved change."""
from datetime import timedelta

import pytest

from codex_usage import allowance_usage_continuity as continuity
from codex_usage.allowance_store import store_observations
from codex_usage.history_quota_journal import TABLE as JOURNAL
from codex_usage.ledger_events import _model_id
from codex_usage.ledger_schema import increment_ledger_revision, open_ledger
from test_allowance_ordered_costs import assert_exact_prefix, compare as prices, revise
from test_allowance_window_cache import AT, breakdown_home, compare as fits, point


@pytest.mark.parametrize("loss", ["earlier", "end", "journal"])
def test_later_quota_change_cannot_hide_earlier_correction(tmp_path, loss):
    path = breakdown_home(tmp_path, projects=2, days=12, extended=True)
    before, _ = fits(path)
    old = before["windows"][0]["start"]
    with open_ledger(path) as writer:
        writer.execute("update quota_observations set used_percent=94 where used_percent=95")
        assert writer.execute("select changes()").fetchone()[0] == 1
        if loss in ("earlier", "journal"):
            writer.execute("delete from allowance_window_dirty where kind='quota'")
        if loss == "journal":
            writer.execute(f"delete from {JOURNAL}")
        store_observations(writer, [point(AT+timedelta(hours=2), 47)], source_key="recent", provenance="parsed")
        if loss == "end":
            writer.execute("update allowance_window_dirty set start=-1e100,end=-1e90 where kind='quota'")
        increment_ledger_revision(writer)
        writer.commit()
    assert old in fits(path)[1]
    revise(path)
    assert fits(path)[1] == []


def test_repair_after_implicit_price_replacement_is_uncertain_until_republished(tmp_path):
    path = breakdown_home(tmp_path, projects=2, days=12, extended=True)
    prices(path)
    with open_ledger(path) as writer:
        writer.execute("pragma recursive_triggers=off")
        writer.execute("""insert or replace into ledger_models
            select model_id,'gpt-6.2-astra' from ledger_models where model_key='gpt-6.1-sol'""")
        assert continuity.read(writer)[1].uncertain
        assert not writer.execute("select 1 from allowance_window_dirty where kind='usage'").fetchone()
        writer.execute("drop trigger allowance_usage_continuity_append")
        increment_ledger_revision(writer)
        writer.commit()
    with open_ledger(path) as repaired:
        assert continuity.read(repaired)[1].uncertain
    assert prices(path, trust_prices=False)[0] == [None]
    assert_exact_prefix(path)
    revise(path)
    assert prices(path) == ([], [])


@pytest.mark.parametrize("dimension", ["model", "source"])
@pytest.mark.parametrize("change", ["move", "deferred_delete"])
def test_reused_parent_id_cannot_keep_the_previous_price_or_tie_order(tmp_path, dimension, change):
    path = breakdown_home(tmp_path, projects=2, days=12, extended=True)
    prices(path)
    table = f"ledger_{dimension}s"
    key, number = f"{dimension}_key", f"{dimension}_id"
    with open_ledger(path) as writer:
        writer.execute("pragma recursive_triggers=off")
        assert writer.execute("pragma foreign_keys").fetchone()[0]
        target = writer.execute(f"""select {dimension}_id from ledger_usage_events e
            join ledger_generations g using(generation_id) join ledger_models m using(model_id)
            where g.status='trusted' and m.model_key='gpt-6.1-sol' limit 1""").fetchone()[0]
        parent = dict(writer.execute(f"select * from {table} where rowid=?", (target,)).fetchone())
        parent[key] = "gpt-6.2-astra" if dimension == "model" else "another-source"
        writer.execute("begin")
        if change == "deferred_delete":
            writer.execute("pragma defer_foreign_keys=on")
            writer.execute(f"delete from {table} where rowid=?", (target,))
        else:
            parent[number] = None
        created = writer.execute(f"insert into {table} ({','.join(parent)}) "
            f"values ({','.join(':'+field for field in parent)})", parent).lastrowid
        if change == "move":
            writer.execute(f"update or replace {table} set rowid=? where rowid=?", (target, created))
        assert not writer.execute("pragma foreign_key_check").fetchall()
        increment_ledger_revision(writer)
        writer.commit()
        assert continuity.read(writer)[1].uncertain
    assert prices(path, trust_prices=False)[0] == [None]
    assert_exact_prefix(path)
    revise(path)
    assert prices(path) == ([], [])


@pytest.mark.parametrize("dimension", ["model", "source"])
@pytest.mark.parametrize("operation", ["key_update", "key_insert"])
def test_replaced_unique_key_cannot_mask_a_price_or_tie_change(tmp_path, dimension, operation):
    path = breakdown_home(tmp_path, projects=2, days=12, extended=True)
    prices(path)
    table, key, number = f"ledger_{dimension}s", f"{dimension}_key", f"{dimension}_id"
    with open_ledger(path) as writer:
        writer.execute("pragma recursive_triggers=off")
        assert writer.execute("pragma foreign_keys").fetchone()[0]
        parents = writer.execute(f"select * from {table} order by rowid limit 2").fetchall()
        displaced, later = map(dict, parents)
        writer.execute("begin")
        writer.execute("pragma defer_foreign_keys=on")
        if operation == "key_update":
            writer.execute(f"update or replace {table} set {key}=? where rowid=?",
                (displaced[key], later[number]))
        else:
            writer.execute(f"insert or replace into {table} ({','.join(displaced)}) "
                f"values ({','.join(':'+field for field in displaced)})", {**displaced, number: None})
        displaced[key] = "gpt-6.2-astra" if dimension == "model" else "restored-under-another-source"
        writer.execute(f"insert into {table} ({','.join(displaced)}) "
            f"values ({','.join(':'+field for field in displaced)})", displaced)
        assert not writer.execute("pragma foreign_key_check").fetchall()
        increment_ledger_revision(writer)
        writer.commit()
        assert continuity.read(writer)[1].uncertain
    assert prices(path, trust_prices=False)[0] == [None]
    assert_exact_prefix(path)
    revise(path)
    assert prices(path) == ([], [])


@pytest.mark.parametrize("model", ["gpt-6.1-sol", "fresh-model"])
def test_model_lookup_does_not_read_existing_usage_or_invalidate_prices(tmp_path, model):
    counts = []
    for days in (8, 32):
        path = breakdown_home(tmp_path / str(days), projects=2, days=days, extended=True)
        prices(path)
        with open_ledger(path) as writer:
            before = continuity.read(writer)
            assert before[1].clean()
            steps = []
            writer.set_progress_handler(lambda: steps.append(1) or 0, 1)
            try:
                assert _model_id(writer, model) > 0
            finally:
                writer.set_progress_handler(None, 0)
            counts.append(len(steps))
            assert continuity.read(writer) == before
    assert counts[1] <= counts[0] + 50


@pytest.mark.parametrize("bad_high", [None, 0, "damaged"])
def test_invalid_model_high_requires_one_repair(tmp_path, bad_high):
    path = breakdown_home(tmp_path, projects=2, days=8, extended=True)
    prices(path)
    with open_ledger(path) as writer:
        writer.execute(f"update {continuity.TABLE} set model_high=?", (bad_high,))
        assert continuity.read(writer) == (True, None)
        increment_ledger_revision(writer)
        writer.commit()
    assert prices(path, trust_prices=False)[0] == [None]
    assert_exact_prefix(path)
    revise(path)
    assert prices(path) == ([], [])


@pytest.mark.parametrize("damage", ["truncated", "empty", "changed", "bound"])
def test_bad_cached_fit_is_rebuilt_without_replaying_unaffected_fits(tmp_path, damage):
    path = breakdown_home(tmp_path, projects=2, days=12, extended=True)
    expected, _ = fits(path)
    with open_ledger(path) as writer:
        first = writer.execute("select cache_key from allowance_window_cache order by start limit 1").fetchone()[0]
        if damage == "bound":
            writer.execute("update allowance_window_cache set end='bad' where cache_key=?", (first,))
        elif damage == "changed":
            writer.execute("""update allowance_window_cache set
                report_json=json_set(report_json, '$.excluded_observations', 12345) where cache_key=?""", (first,))
        else:
            writer.execute("update allowance_window_cache set report_json=? where cache_key=?",
                           ("{" if damage == "truncated" else "{}", first))
        increment_ledger_revision(writer)
        writer.commit()
    result, built = fits(path)
    assert result == expected
    assert built == [expected["windows"][0]["start"]]
    revise(path)
    assert fits(path)[1] == []
