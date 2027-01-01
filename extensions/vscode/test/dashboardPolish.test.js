const assert = require("node:assert/strict");
const test = require("node:test");
const { decorateUsageReport, renderStorageReport, retainUsageReport, WEBVIEW_COMMANDS } = require("../out/reportHtml");

const state = {
  range: "Today", theme: "night", projectCount: 0, loadedSeconds: 0.12, cacheHit: false,
  version: "3.1.0", view: "usage", lastCaptureAt: "2026-12-18T21:13:00.000Z",
  reportScope: { day_start: Date.parse("2026-12-18T05:00:00Z") / 1000, timezone: "America/Toronto" },
};
const document = body => `<html><head></head><body><main class="report-shell">${body}</main></body></html>`;
const render = (body, controls = {}) => decorateUsageReport(document(body), { ...state, ...controls }, "resource:");
const speed = '<h2 id="observed-speed-heading">Observed Output Speed</h2>';
const capture = '<a href="command:codexUsage.captureNow">Capture usage</a>';
const ledger = '<div class="notice warning" role="status"><strong>Incomplete ledger coverage.</strong> Only verified usage is included. Missing opening history in 1 continuation sources.</div>';
const notice = '<p class="notice warning">Missing opening history: &lt;Studio&gt; $&amp; $1. Verified later usage is included.</p>';

function footer(html) {
  const parts = html.split('<footer class="cu-warnings"');
  assert.equal(parts.length, 2);
  assert.ok(parts[1].endsWith("</footer></main></body></html>"));
  return parts;
}

test("only an active fixed project selection has a shortcut; CSV remains command-palette only", () => {
  const html = render(speed);
  assert.match(html, /title="Range: Today"[^>]*>.*Dec 18, 2026/);
  assert.doesNotMatch(html, /command:codexUsage\.(selectProjects|exportAgentActivityCsv)|All Projects|<footer|Captured token usage/);
  assert.ok(!WEBVIEW_COMMANDS.includes("codexUsage.exportAgentActivityCsv"));
  const palette = require("../package.json").contributes.commands.map(item => item.command);
  for (const cmd of ["codexUsage.selectProjects", "codexUsage.exportAgentActivityCsv"]) assert.ok(palette.includes(cmd));
  const subset = render(speed, { projectCount: 54 });
  assert.match(subset, /command:codexUsage.selectProjects" title="54 projects selected\./);
  assert.match(subset, /Filtered/);
  assert.doesNotMatch(subset, />54 Projects</);
});

test("the calendar uses yesterday in the collector timezone across a short day; invalid scopes fall back", () => {
  const reportScope = { timezone: "America/Toronto", day_start: Date.parse("2026-03-09T04:00:00Z") / 1000 };
  assert.match(render(speed, { range: "Yesterday", reportScope }), />Mar 8, 2026</);
  for (const scope of [undefined, { ...reportScope, timezone: "Bad/Zone" }, { ...reportScope, day_start: NaN }]) {
    assert.match(render(speed, { reportScope: scope }), />Today</);
  }
  assert.match(render(speed, { range: "$1 <value> & test" }), />\$1 &lt;value&gt; &amp; test</);
});

test("all known warnings follow speed in one visible footer, preserving every number and action", () => {
  const kpi = '<div class="kpi-detail">88% of tokens priced</div>';
  const api = '<p class="notice">API USD excludes 3,421 tokens from models without API USD rates.</p>';
  const unknown = '<p class="notice warn">No price data is available for 527 tokens; these models have neither API USD nor Codex credit rates.</p>';
  const allowance = `<p class="muted allowance-warning">Reading outdated. ${capture} to refresh.</p>`;
  const missing = '<p class="muted allowance-warning">Estimate uses incomplete history.</p>';
  const image = '<p class="muted">No recorded image-generation activity was found for this selection. Historical image coverage is incomplete, so this selection may omit earlier activity. 313 complete, 0 pending, 9 unavailable task owners across 2,482 artifacts.</p>';
  const [top, end] = footer(render(ledger + kpi + api + unknown + allowance.repeat(2) + missing + image + notice + speed));
  assert.ok(top.includes(kpi) && top.includes(speed));
  assert.match(top, /No recorded image-generation activity was found for this selection\.<\/p>/);
  assert.doesNotMatch(top, /Incomplete ledger|Missing opening history|Reading outdated|<p class="notice|Estimate uses incomplete history|No price data|Historical image coverage/);
  assert.doesNotMatch(end, /<details|popover=| hidden[ >]/);
  for (const fact of ["Incomplete ledger coverage.", "3,421", "527", "Reading outdated.", capture,
    "Estimate uses incomplete history.", "2,482 artifacts", "&lt;Studio&gt; $&amp; $1"]) {
    assert.equal(end.split(fact).length, 2, fact);
  }
});

test("large issued charts stay byte-exact, including when notices move after them", () => {
  const chart = '<section class="section usage-breakdown" data-scope="issued"><a href="command:codexUsage.navigateBreakdown?%24%26">Hourly</a>'
    + "123 $&amp; $1".repeat(10000) + "</section>" + speed;
  for (const input of [ledger + notice + chart, ledger + chart + notice]) {
    const [top, end] = footer(render(input));
    assert.ok(top.endsWith(chart));
    assert.ok(end.includes("Incomplete ledger coverage.") && end.includes("&lt;Studio&gt; $&amp; $1"));
  }
});

test("only overlay diagnostics leave the issued charts; values, scopes and speed stay in place", () => {
  const start = '<section class="section usage-breakdown" data-scope="issued">';
  const values = '<p class="ub-note">Selected range: 2026-12-18 to 2026-12-18</p>';
  const link = '<a href="command:codexUsage.navigateBreakdown?%24%26">Hourly</a>';
  const issues = [
    "Weekly overlay unavailable: no supported in-domain captured readings.",
    "Balance overlay unavailable: no supported in-domain captured readings.",
    "Conflicting account readings excluded from the overlay.",
  ];
  for (const message of issues) {
    const diagnostic = '<p class="ub-note">' + message + '</p>';
    const [top, end] = footer(render(start + values + diagnostic + link + diagnostic + "</section>" + speed));
    assert.ok(top.endsWith(start + values + link + "</section>" + speed));
    assert.equal(end.split(message).length, 2);
  }
});

test("heatmap scale is shown only for a measured grid, without rewriting the cells", () => {
  const heading = "<h2>Hourly Heatmap</h2>";
  const grid = '<div class="heatmap-grid"><span class="heatmap-cell heat-3" tabindex="0">$2.15</span></div>';
  const html = render(heading + grid);
  assert.equal((html.match(/class="cu-heat-key"/g) || []).length, 1);
  assert.ok(html.includes(grid));
  assert.equal((html.match(/<i class="heat-\d"/g) || []).length, 5);
  assert.doesNotMatch(render(heading + '<p class="empty-chart">No usage</p>'), /class="cu-heat-key"/);
});

test("empty results and unknown notices stay in place; no empty warnings section", () => {
  const empty = '<p class="notice">No verified usage in this selection.</p>';
  const other = '<p class="notice">New message from another report version.</p>';
  const html = render(empty + other + speed);
  assert.ok(html.includes(empty + other + speed));
  assert.doesNotMatch(html, /<footer/);
});

test("retained data stays dated and cannot replay old commands, including stale quota links", () => {
  const body = ledger + `<p class="muted allowance-warning">Reading outdated. ${capture} to refresh.</p>` + speed;
  const [top, end] = footer(retainUsageReport(document(body), { ...state, lastCaptureFailed: true },
    "resource:", 1234567890000, "Lost <connection> $1"));
  assert.match(top, /Last verified/);
  assert.doesNotMatch(top, /Capture failed|Refresh failed|Last captured|Retry loading/);
  assert.match(end, /Capture failed/);
  assert.match(end, /Refresh failed/);
  assert.match(end, /Lost &lt;connection&gt; \$1/);
  assert.match(end, /command:codexUsage.refreshDashboard/);
  assert.doesNotMatch(end, /command:codexUsage.captureNow/);
  assert.match(end, /aria-disabled="true">Capture usage/);
});

test("storage diagnostics sit below all rows and stay escaped", () => {
  const [top, end] = footer(renderStorageReport({
    task_trees: [], totals: { total_bytes: 0, root_bytes: 0, descendant_bytes: 0, task_tree_count: 0, physical_file_count: 0 },
    diagnostics: ["Local <test> warning"],
  }, { ...state, view: "storage", projectCount: 1 }, "resource:"));
  assert.match(top, /Largest Task Trees/);
  assert.match(top, /selectProjects" title="1 project selected/);
  assert.doesNotMatch(top, /Local &lt;test|selectRange/);
  assert.match(end, /Local &lt;test&gt; warning/);
});

test("pricing and section help remain accessible without enabling scripts or changing issued links", () => {
  const intro = '<div class="usage-view-context"><div class="muted summary-line">Usage range: Today | Pricing table as of 2026-12-11</div><div class="muted summary-line">Pricing uses rates effective at each usage event. Standard estimates.</div></div>';
  const known = '<h2>Project Breakdown</h2><p class="muted section-help">Root task token usage includes side chats stored in the parent task.</p>';
  const alternate = '<h2>Project Breakdown</h2><p class="muted section-help">Other text.</p>';
  const link = '<a href="command:codexUsage.navigateBreakdown?%5B%7B%22test%22%3A1%7D%5D">Tokens</a>';
  const html = render(intro + '<section class="kpis"><div class="kpi-label">API-Equivalent Cost</div></section>' + known + alternate + link);
  assert.ok(html.includes(alternate) && html.includes(link));
  for (const id of ["pricing", "breakdown"]) {
    assert.ok(html.includes(`popovertarget="cu-${id}"`) && html.includes(`id="cu-${id}" popover="auto"`));
  }
  assert.match(html, /Pricing table as of 2026-12-11/);
  assert.match(html, /side chats stored/);
  assert.doesNotMatch(html, /<script|onclick=/);
});

test("partial capture stays next to totals when detailed warnings move below the charts", () => {
  const status = '<p class="capture-coverage" role="status">Partial history. 2 files pending.</p>';
  const [body, end] = footer(render(ledger + status + '<div class="kpi">Verified</div>' + speed));
  assert.ok(body.includes(status + '<div class="kpi">Verified</div>'));
  assert.ok(end.includes("Incomplete ledger coverage.") && !end.includes(status));
});
