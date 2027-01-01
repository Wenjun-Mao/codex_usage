const assert = require("node:assert/strict");
const test = require("node:test");
const { LastVerifiedUsage } = require("../out/lastVerifiedUsage");
const { DashboardRefresh } = require("../out/dashboardRefresh");
const { DashboardNavigation } = require("../out/dashboardNavigation");

const controls = { view: "usage", theme: "auto", range: "Today", projectCount: 0, lastCaptureAt: "", version: "test",
  cacheHit: true, loadedSeconds: 0.1 };

function fixture(now) {
  const status = {
    ledger_revision: 10, speed: { metric_version: 1 }, coverage: { complete: true },
    report_scope: { timezone: "America/Toronto", auto_transitions: true, ledger_instance: "fixture", day_start: now / 1000 - 1, day_end: now / 1000 + 80_000 },
    plan_allowance: { plan: "pro", last_probe_at: "test-probe", active_buckets: [] },
    capabilities: ["image-generation-accounting", "observed-output-speed-v1",
      "usage-allowance-breakdown-v1", "on-demand-allowance-history-v1"],
  };
  const historyState = { period_page: 0, uncertain_page: 0, kind: "", index: -1, fit_page: 0,
    capture_page: 0, capture_order: "newest" };
  const action = { scope: "a".repeat(64), state: historyState };
  const report = {
    html: '<html><head></head><body><main>Verified tokens <a href="command:codexUsage.navigateAllowanceHistory?fixture">Load allowance history</a></main></body></html>',
    status, report_scope: status.report_scope, ledger_revision: 10, cache_hit: true, elapsed_seconds: 0.1,
    allowance_navigation: { scope: action.scope, state: historyState, actions: [action], deferred: true },
  };
  return { status, report, action };
}

test("retained content requires the same ledger, account reading, selection and collector day", () => {
  const now = Date.now();
  const { status, report } = fixture(now);
  const view = new LastVerifiedUsage();
  view.accept("collector", "range=today", report, controls, now);
  const retain = (candidate, collector = "collector", query = "range=today", time = now + 100) =>
    view.retain(collector, query, candidate, controls, "fixture", "<error>", time);
  const { html } = retain(status);
  assert.match(html, /Verified tokens/);
  assert.match(html, /Last verified/);
  assert.match(html, /Refresh failed/);
  assert.match(html, /&lt;error&gt;/);
  assert.match(html, /aria-disabled="true">Load allowance history/);
  assert.match(html, /href="command:codexUsage.refreshDashboard"/);
  assert.doesNotMatch(html, /href="command:codexUsage.navigateAllowanceHistory/);
  assert.doesNotMatch(html, /href="command:codexUsage.exportAgentActivityCsv/);
  assert.equal(retain(status, "other-machine"), undefined);
  assert.equal(retain(status, "collector", "range=today&project_key=other"), undefined);
  assert.equal(retain(status, "collector", "range=all"), undefined);
  assert.equal(retain(status, "collector", "range=today", now + 80_000_000), undefined);
  assert.equal(retain(status, "collector", "range=today", now - 2000), undefined);
  assert.equal(retain({ ...status, plan_allowance: { ...status.plan_allowance, last_probe_at: "other" } }), undefined);
  assert.equal(retain({ ...status, report_scope: { ...status.report_scope, ledger_instance: "replacement" } }), undefined);
  assert.equal(retain({ ...status, report_scope: { ...status.report_scope, auto_transitions: false } }), undefined);
  assert.equal(retain({ ...status, report_scope: undefined }), undefined);
});

test("a retained report uses only a current, same-scope capture failure for its warnings", () => {
  const now = Date.now();
  const { status, report } = fixture(now);
  const previousCapture = new Date(now - 2_000).toISOString();
  const failedCapture = new Date(now - 1_000).toISOString();
  const view = new LastVerifiedUsage();
  view.accept("collector", "range=today", { ...report, status: {
    ...status, last_capture_outcome: "success", last_capture_at: previousCapture,
  } }, { ...controls, lastCaptureAt: previousCapture }, now);
  const retain = (candidate, collector = "collector", query = "range=today") =>
    view.retain(collector, query, candidate, controls, "fixture", undefined, now);

  for (const outcome of ["failed", "interrupted"]) {
    const failure = { ...status, last_capture_outcome: outcome, last_capture_at: failedCapture,
      last_capture_error: "/private/path/history.jsonl" };
    assert.match(retain(failure).html, /Capture failed/);
    assert.doesNotMatch(retain(failure).html, /Last captured|history\.jsonl/);
    assert.match(retain(failure).html, /Verified tokens/);
    assert.match(retain(failure).html, /Last verified/);
    assert.doesNotMatch(retain({ ...failure, ledger_revision: status.ledger_revision - 1 }).html, /Capture failed/);
    assert.doesNotMatch(retain({ ...failure, last_capture_at: new Date(now - 3_000).toISOString() }).html, /Capture failed/);
    assert.equal(retain(failure, "different-collector"), undefined);
    assert.equal(retain(failure, "collector", "range=all"), undefined);
  }
});

test("refresh uses scoped, read-only fallback, then accepts a fresh issued action", async t => {
  const { action, status, report } = fixture(Date.now());
  const navigation = new DashboardNavigation();
  const refresh = new DashboardRefresh(navigation);
  t.after(() => refresh.close());
  const webview = { cspSource: "fixture", html: "" };
  let fail = false;
  const client = {
    dashboardIdentity: () => "machine",
    takeHealthStatus: () => status,
    async get(url) {
      assert.match(url, /^\/v1\/report\?/u);
      if (fail) throw new Error("temporary outage");
      return report;
    },
  };
  const context = {
    webview, view: "usage", controls: () => controls, acquire: async () => client,
    reportQuery: () => new URLSearchParams("range=today"), log() {},
  };
  await refresh.run(context, {});
  assert.match(webview.html, /href="command:codexUsage.navigateAllowanceHistory/);
  fail = true;
  await refresh.run(context, { status: { ...status, last_capture_outcome: "failed",
    last_capture_at: new Date().toISOString(), last_capture_error: "private-filename.jsonl" } });
  assert.match(webview.html, /Capture failed/);
  assert.match(webview.html, /Verified tokens/);
  assert.match(webview.html, /temporary outage/);
  assert.match(webview.html, /Last verified/);
  assert.doesNotMatch(webview.html, /Last captured|private-filename\.jsonl/);
  assert.equal(navigation.allowance(action), false);
  fail = false;
  await refresh.run(context, {});
  assert.match(webview.html, /href="command:codexUsage.navigateAllowanceHistory/);
  assert.doesNotMatch(webview.html, /Capture failed/);
  assert.equal(navigation.allowance(action), true);
});

test("a report from the preceding collector day is replaced once before exposure", async t => {
  const { status, report } = fixture(Date.now());
  const refresh = new DashboardRefresh(new DashboardNavigation());
  t.after(() => refresh.close());
  const renders = [];
  const webview = { cspSource: "fixture", set html(value) { renders.push(value); } };
  let gets = 0;
  const client = {
    dashboardIdentity: () => "machine",
    takeHealthStatus: () => status,
    async get() {
      if (++gets === 1) return { ...report, html: "<html>Expired screen</html>",
        report_scope: { ...report.report_scope, day_start: 0, day_end: 1 } };
      return report;
    },
  };
  await refresh.run({ webview, view: "usage", controls: () => controls,
    acquire: async () => client, reportQuery: () => new URLSearchParams("range=today"), log() {} }, {});
  assert.equal(gets, 2);
  assert(renders.every(html => !html.includes("Expired screen")));
  assert.match(renders.at(-1), /Verified tokens/);
});

test("failed transfer to another descriptor cannot repaint the old trusted frame", async t => {
  const { action, status, report } = fixture(Date.now());
  const navigation = new DashboardNavigation();
  const refresh = new DashboardRefresh(navigation);
  t.after(() => refresh.close());
  const webview = { cspSource: "fixture", html: "" };
  let identity = "first", replace = false;
  const client = {
    dashboardIdentity: () => identity,
    takeHealthStatus: () => status,
    async get() {
      if (replace) {
        identity = "replacement";
        throw new Error("Replacement collector rejected the report");
      }
      return report;
    },
  };
  const context = { webview, view: "usage", controls: () => controls,
    acquire: async () => client, reportQuery: () => new URLSearchParams("range=today"), log() {} };
  await refresh.run(context, {});
  assert(navigation.allowance(action));
  replace = true;
  await refresh.run(context, {});
  assert.match(webview.html, /Replacement collector rejected/);
  assert.doesNotMatch(webview.html, /Last verified|Verified tokens/);
  assert.equal(navigation.allowance(action), false);
  assert.equal(refresh.needsAutomaticRefresh(client, status), true);
});

test("new collector supersedes an outstanding report without repeated same-collector refresh", async t => {
  const { status, report } = fixture(Date.now());
  const refresh = new DashboardRefresh(new DashboardNavigation());
  t.after(() => refresh.close());
  const webview = { cspSource: "fixture", html: "" };
  const context = { webview, view: "usage", controls: () => controls,
    reportQuery: () => new URLSearchParams("range=today"), log() {} };
  let finish;
  const old = { dashboardIdentity: () => "old", takeHealthStatus: () => status,
    get: () => new Promise(resolve => { finish = resolve; }) };
  const replacement = { dashboardIdentity: () => "replacement", takeHealthStatus: () => status,
    get: async url => {
      assert(!url.includes("allowance_action"));
      return { ...report, html: report.html.replace("Verified tokens", "Updated generation") };
    } };
  const pending = refresh.run({ ...context, acquire: async () => old }, {});
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(refresh.needsAutomaticRefresh(old, status), false);
  assert.equal(refresh.needsAutomaticRefresh(replacement, status), true);
  await refresh.run({ ...context, acquire: async () => replacement }, {});
  finish(report);
  await pending;
  assert.match(webview.html, /Updated generation/);
  assert.doesNotMatch(webview.html, /Verified tokens/);
  assert.equal(refresh.needsAutomaticRefresh(replacement, status), false);
  const late = refresh.run({ ...context, acquire: async () => old }, {});
  await new Promise(resolve => setImmediate(resolve));
  refresh.close();
  webview.html = "disposed";
  finish(report);
  await late;
  assert.equal(webview.html, "disposed");
});

test("a retained complete report flags newly partial evidence without changing its values", () => {
  const now = Date.now();
  const { status, report } = fixture(now);
  const view = new LastVerifiedUsage();
  view.accept("collector", "range=today", report, controls, now);
  const retain = change => view.retain("collector", "range=today", { ...status, ...change },
    controls, "fixture", "offline", now + 100).html;
  const warning = /Latest history is partial/;
  const coverage = { complete: false, pending_files: 2 };
  assert.match(retain({ coverage }), warning);
  assert.match(retain({ coverage }), /Verified tokens/);
  assert.doesNotMatch(retain({ ledger_revision: 9, coverage }), warning);
  assert.doesNotMatch(retain({}), warning);
});
