"use strict";

// VS Code's extension test entry point. Do not activate, patch, call commands,
// request reports, or shut down the agent on the extension's behalf.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { ID, wait } = require("../../../editor/webview.cjs");
const { Desktop } = require("./controls.cjs");

function same(actual, expected) {
  assert(path.isAbsolute(actual) && path.relative(actual, expected) === "");
}

function active(vscode) {
  const tab = vscode.window.tabGroups.activeTabGroup.activeTab;
  assert(tab?.input instanceof vscode.TabInputWebview);
  assert(tab.input.viewType.endsWith("codexUsageDashboard"));
}

exports.run = async function () {
  const vscode = require("vscode");
  const env = process.env;
  const root = path.resolve(__dirname, "../../../..");
  const step = Number(env.DESKTOP_PASS);
  assert([1, 2].includes(step) && process.platform === "win32");
  assert.equal(env.CODEX_USAGE_NATIVE_PROFILE, undefined);
  same(fs.realpathSync(root), root);
  for (const [key, relative] of Object.entries({
    CODEX_HOME: "codex", CODEX_USAGE_DATA_DIR: "settings", CODEX_CLI_PATH: "probe-disabled",
    USERPROFILE: "home", HOME: "home", VSCODE_PORTABLE: "data",
  })) same(env[key], path.join(root, relative));
  const marker = path.join(root, ".codex-usage-sandbox");
  if (env.DESKTOP_ID === ID) {
    same(env.CODEX_USAGE_NATIVE_SANDBOX, root);
    assert.equal(fs.readFileSync(marker, "utf8"), "codex-usage-test-v1\n");
  } else {
    assert.equal(env.CODEX_USAGE_NATIVE_SANDBOX, undefined);
    assert(!fs.existsSync(marker));
  }
  const exchange = path.join(root, "pass-" + step);
  const write = (name, value) => {
    const file = path.join(exchange, name);
    fs.writeFileSync(file + ".pending", JSON.stringify(value), { flag: "wx" });
    fs.renameSync(file + ".pending", file);
  };
  const read = name => wait(() => {
    const file = path.join(exchange, name);
    return fs.existsSync(file) && JSON.parse(fs.readFileSync(file, "utf8"));
  }, name);

  let phase = "activation";
  let ui;
  try {
    assert(!vscode.workspace.workspaceFolders?.length);
    const ext = vscode.extensions.getExtension(env.DESKTOP_ID);
    assert(ext && ext.id.toLowerCase() === env.DESKTOP_ID);
    same(ext.extensionPath, path.join(root, "extensions", "trial"));
    assert.equal(ext.packageJSON.version, env.DESKTOP_VERSION);
    await wait(() => ext.isActive, phase, 45000);
    write("ready", { host: process.pid });
    phase = "ownership";
    const { port, endpoint, tokens, events, increment } = await read("authorized");
    ui = new Desktop({ port, endpoint }, env.DESKTOP_ID);
    phase = "status";
    await ui.open();
    phase = "initial-total";
    const before = await ui.read(tokens, events);
    active(vscode);
    phase = "append";
    write("advance", {});
    await read("appended");
    phase = "capture";
    const { doc } = await ui.read(tokens, events);
    active(vscode);
    await ui.click(doc, doc.capture);
    phase = "fresh-total";
    const after = await ui.read(tokens + increment, events + 1);
    active(vscode);
    write("result", {
      activated: ext.isActive, opened: "status-bar", captured: "webview",
      visible_tokens: [before.tokens, after.tokens], visible_events: [before.events, after.events],
      vscode: vscode.version,
    });
    phase = "finish";
    await read("done");
  } catch (error) {
    // Preserve only a static harness line, never exception text or a raw stack.
    const site = String(error.stack).match(/[\\/](observer|controls|webview)\.cjs:(\d+):/);
    write("failed", { phase, site: site && site[1] + ".cjs:" + site[2] });
    throw new Error("Desktop check failed at " + phase);
  } finally {
    ui?.cdp.close();
  }
};
