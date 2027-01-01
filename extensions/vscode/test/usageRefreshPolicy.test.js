const assert = require("node:assert/strict");
const test = require("node:test");

const {
  usageReportNeedsRefresh,
  usageStatusFingerprint,
} = require("../out/usageRefreshPolicy");

function status(overrides = {}) {
  return {
    ledger_revision: 12,
    last_capture_at: "2026-09-04T12:00:00Z",
    last_capture_outcome: "success",
    last_capture_error: "",
    coverage: {
      complete: false,
      fraction: 0.5,
      stale_sources: 0,
      pending_files: 10,
      pending_bytes: 1_000,
    },
    ...overrides,
  };
}

test("an open usage report refreshes only after meaningful ledger status changes", () => {
  const rendered = status();
  const fingerprint = usageStatusFingerprint(rendered);

  assert.equal(usageReportNeedsRefresh(undefined, rendered), false);
  assert.equal(usageReportNeedsRefresh(fingerprint, rendered), false);
  assert.equal(
    usageReportNeedsRefresh(fingerprint, status({
      last_capture_at: "2026-09-04T12:01:00Z",
    })),
    false,
  );
  assert.equal(
    usageReportNeedsRefresh(fingerprint, status({ ledger_revision: 13 })),
    true,
  );
  assert.equal(
    usageReportNeedsRefresh(fingerprint, status({
      coverage: { ...rendered.coverage, fraction: 0.75, pending_bytes: 500 },
    })),
    true,
  );
});

test("capture failure, recovery and changed coverage refresh at one revision", () => {
  const good = status();
  const rendered = usageStatusFingerprint(good);
  for (const outcome of ["failed", "interrupted"]) {
    const failed = status({ last_capture_outcome: outcome, last_capture_error: "private details" });
    const flagged = usageStatusFingerprint(failed);
    assert.equal(usageReportNeedsRefresh(rendered, failed), true);
    assert.equal(usageReportNeedsRefresh(flagged, good), true);
    assert.equal(usageReportNeedsRefresh(flagged, { ...failed, last_capture_error: "changed" }), false);
    assert.equal(flagged.includes("private details"), false);
  }
  const changed = status({ coverage: { ...good.coverage, source_state: "new" } });
  assert.equal(usageReportNeedsRefresh(rendered, changed), true);
});

test("quota freshness and elapsed deadlines refresh without ledger mutations", () => {
  const originalNow = Date.now;
  try {
    Date.now = () => 99_000;
    const quota = { probe_status: "fresh", active_buckets: [{ limit_id: "codex", duration_minutes: 10080, resets_at: 100 }] };
    const current = status({ plan_allowance: quota });
    const fingerprint = usageStatusFingerprint(current);
    assert.equal(usageReportNeedsRefresh(fingerprint, current), false);
    Date.now = () => 101_000;
    assert.equal(usageReportNeedsRefresh(fingerprint, current), true);
    Date.now = () => 99_000;
    assert.equal(usageReportNeedsRefresh(fingerprint, status({ plan_allowance: { ...quota, probe_status: "stale" } })), true);
  } finally {
    Date.now = originalNow;
  }
});

test("coverage and allowance evidence refresh in either direction at one revision", () => {
  const sample = status({
    speed: { revision: 1, metric_version: 2, complete: 1, pending: 1, unmeasurable: 0 },
    image_backfill: { status: "pending", complete: false, pending_tasks: 1 },
    plan_allowance: { probe_age_seconds: 5, probe_status: "fresh", active_buckets: [
      { limit_id: "codex", duration_minutes: 10080, resets_at: 101, used_percent: 20 },
    ] },
  });
  const fingerprint = usageStatusFingerprint(sample);
  const quota = sample.plan_allowance;
  for (const patch of [
    { speed: { ...sample.speed, pending: 0, complete: 2 } },
    { image_backfill: { status: "complete", complete: true, pending_tasks: 0 } },
    ...[{ used_percent: 30 }, { resets_at: 102 }].map(change =>
      ({ plan_allowance: { ...quota, active_buckets: [{ ...quota.active_buckets[0], ...change }] } })),
  ]) {
    const changed = { ...sample, ...patch };
    assert.equal(usageReportNeedsRefresh(fingerprint, changed), true);
    assert.equal(usageReportNeedsRefresh(usageStatusFingerprint(changed), sample), true);
  }
  assert.equal(usageReportNeedsRefresh(fingerprint, { ...sample,
    plan_allowance: { ...quota, diagnostics: "irrelevant", probe_age_seconds: 10 } }), false);
});
