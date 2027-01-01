const { test } = require("node:test");
const assert = require("node:assert/strict");
const Module = require("node:module");
const { decorateUsageReport, retainUsageReport } = require("../out/reportHtml");

const now = Date.parse("2027-01-01T03:01:00Z");
const reportScope = { timezone: "America/Toronto", day_start: Date.parse("2026-12-31T05:00:00Z") / 1000 };
const state = { reportScope, range: "Today", theme: "night", view: "usage", loadedSeconds: 0,
  lastCaptureAt: "2027-01-01T02:50:00Z" };
const page = '<html><head></head><body><main class="report-shell">Usage</main></body></html>';

function clock(t) {
  const prev = process.env.TZ;
  process.env.TZ = "UTC";
  t.after(() => { if (prev === undefined) delete process.env.TZ; else process.env.TZ = prev; });
  t.mock.timers.enable({ apis: ["Date"], now });
}

test("capture, failure and retained timestamps use the same calendar as the range", t => {
  clock(t);
  const html = decorateUsageReport(page, state, "resource:");
  assert.match(html, /Dec 31, 2026/);
  const stamp = new Date(state.lastCaptureAt).toLocaleString(undefined,{ timeZone:"America/Toronto" });
  assert.ok(html.includes("Last captured " + stamp));
  assert.ok(decorateUsageReport(page, { ...state, lastCaptureFailed:true }, "resource:")
    .includes("Capture failed</strong> · " + stamp));
  assert.ok(retainUsageReport(page, state, "resource:", Date.parse(state.lastCaptureAt))
    .includes("Last verified " + stamp));
});

test("custom ranges default to seven report dates and reject invalid calendar days", async t => {
  clock(t);
  const prompts = [];
  const window = { showInputBox: async options => {
    prompts.push(options);
    return options.value;
  }};
  const load = Module._load;
  t.mock.method(Module, "_load", function(name, ...args) {
    return name === "vscode" ? { window } : load.call(this,name,...args);
  });
  const { selectCustomRange } = require("../out/customRangeSelection");
  const result = await selectCustomRange(undefined, reportScope.timezone);
  assert.deepEqual(result, { startDate: "2026-12-25", endDate: "2026-12-31" });
  for (const value of ["0000-01-01","2026-02-29","2026-11-31","2026-00-00"]) {
    assert.match(prompts[0].validateInput(value), /valid YYYY-MM-DD/);
  }
  assert.equal(prompts[0].validateInput("2024-02-29"), undefined);
  assert.match(prompts[1].validateInput("2027-01-01"), /future/);
  assert.match(prompts[1].validateInput("2026-12-24"), /on or after/);
  assert.deepEqual(await selectCustomRange(undefined, "Asia/Kolkata"),
    { startDate: "2026-12-26", endDate: "2027-01-01" });
});
