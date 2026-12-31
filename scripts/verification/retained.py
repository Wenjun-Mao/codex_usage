"""Read a staged collector's SQLite output without product imports or a second writer."""
from contextlib import closing, contextmanager
from pathlib import Path
import sqlite3


def ledger_database_path(home):
    return home / ".codex-usage" / "usage-ledger.sqlite3"


@contextmanager
def read_ledger(path):
    with closing(sqlite3.connect(Path(path).as_uri()+"?mode=ro", uri=True)) as db:
        db.row_factory = sqlite3.Row
        yield db


def retained(db):
    # Ignore physical row IDs and superseded generations, but preserve exact
    # per-source order, values and attribution across backup/restore and WAL work.
    return [tuple(row) for row in db.execute("""
        select s.path,u.source_record_index,u.timestamp,u.timestamp_us,u.task_id,u.turn_id,
            u.parent_task_id,u.usage_role,u.input_tokens,u.cached_input_tokens,u.cache_write_input_tokens,
            u.output_tokens,u.reasoning_output_tokens,u.total_tokens,m.model_key,
            p.project_key,p.label,c.project_aliases_json,c.cwd,c.repository_url,
            c.git_branch,c.effort,c.collaboration_mode
        from ledger_usage_events u join ledger_generations g using(generation_id)
        join ledger_sources s using(source_id) join ledger_models m using(model_id)
        join ledger_contexts c using(context_id) join ledger_projects p on p.project_id=c.project_id
        where g.status='trusted' order by s.source_key,u.source_record_index
    """)]
