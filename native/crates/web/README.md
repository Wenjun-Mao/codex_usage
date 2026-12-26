# Private review worker

## Managed private service

The opt-in `codex-usage-private` binary uses the same Rust reporting
libraries but a different entry point. It accepts no argv options.
Its owner-only installation fixes the source ledger, worker identity
and peer keys. A live backup requires active adoption; serving and
merging operate on detached generations. See the
[host contract and tests](../../private-host/README.md).

## Offline review

The following applies only to `codex-usage-review`.

The parent executable forwards its complete argv to `usage_web::run`. Arguments
after argv[0] are the absolute review state directory and, for a backup, the
absolute source database. Each invocation reads a single JSON request from
stdin (256 KiB maximum). Exit 0 means stdout is one JSON result, including an
expired issued scope. Other errors must exit nonzero.

Set `CODEX_USAGE_NATIVE_SANDBOX` to a trusted private temporary directory
containing both state and synthetic source. The launcher owns the root and
generation directories; do not allow untrusted processes to change this tree.
The caller creates an empty snapshot directory before backup and discards it
on failure or unchanged output. Only the generation copy is writable by the
renderer. Recovery and queries do not require an accessible backup source.

`review-worker.patch` is an optional adapter for an **offline staged copy** of
`release-214-repair/review.cjs`. Apply with `git apply` in that copy, undo with
`git apply -R`. Set `CODEX_USAGE_NATIVE_REVIEW_WORKER` to the absolute worker
executable and pass the sandbox variable above. The patch only replaces the
worker invocation; it does not convert the fleet process, alter host access
checks or start any services.

From `native`, run `cargo test -p usage-web`. The process suite launches itself
as a separate worker per request. It uses private temporary SQLite fixtures
and requires neither a Python interpreter nor Node.
