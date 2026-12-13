"""Bind disposable cache entries to the file opened by a report reader."""

from contextlib import contextmanager
from pathlib import Path
from typing import NamedTuple


class LedgerFile(NamedTuple):
    path: str
    device: int
    inode: int

    def matches(self, path: str | Path | None = None) -> bool:
        return self == identify(self.path if path is None else path)


def identify(path: str | Path) -> LedgerFile | None:
    try:
        path = Path(path).absolute()
        info = path.stat()
    except OSError:
        return None
    if not info.st_ino:
        return None
    return LedgerFile(str(path), info.st_dev, info.st_ino)


def snapshot_file(connection):
    from codex_usage.ledger_schema import ReadOnlyLedgerConnection

    if isinstance(connection, ReadOnlyLedgerConnection) and connection.in_transaction:
        source = connection.ledger_file
        if source is not None and source.matches():
            return source
    return None


@contextmanager
def cache_writer(path, source):
    from codex_usage.ledger_schema import open_ledger

    if source is None or not source.matches(path):
        yield None
        return
    with open_ledger(path) as writer:
        writer.execute("begin immediate")
        # The pathname must still name the same file after the writer opened.
        yield writer if source.matches(path) else None


def commit_cache_write(writer, path, source):
    if not source.matches(path):
        return False
    writer.commit()
    return True
