// Disposable real VS Code host; rendered-input acceptance is owned by Python.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const Module = require("node:module");
const vscode = require("vscode");
const { randomUUID } = require("node:crypto");

// The Python reader polls these paths independently, including between
// phases. Never let it see a newly created or truncated partial record.
function publishSignal(file, contents) {
  const temporary = file + "." + randomUUID();
  try {
    fs.writeFileSync(temporary, contents, { flag: "wx", mode: 0o600 });
    fs.renameSync(temporary, file);
  } catch (error) {
    fs.rmSync(temporary, { force: true });
    throw error;
  }
}

exports.run = async function () {
  const root = process.env.CODEX_SPEED_ACCEPTANCE_ROOT;
  assert(root && process.env.CODEX_HOME.startsWith(root));
  const originalLoad = Module._load;
  let panel, options, restoreClient;
  const windowDescriptors = Object.getOwnPropertyDescriptors(vscode.window);
  windowDescriptors.createWebviewPanel = { value: (...args) => {
    options = args[3]; panel = vscode.window.createWebviewPanel(...args); return panel;
  }, enumerable: true };
  const descriptors = Object.getOwnPropertyDescriptors(vscode);
  descriptors.window = { value: Object.create(null, windowDescriptors), enumerable: true };
  const api = Object.create(null, descriptors);
  Module._load = function (request, parent, ...rest) {
    if (request === "vscode" && parent?.filename.startsWith(path.join(root, "extension"))) return api;
    return originalLoad.call(this, request, parent, ...rest);
  };
  const evidence = { synthetic_only: true, native_vscode: vscode.version };
  try {
    const extension = vscode.extensions.getExtension("wenjun-mao.codex-usage-dashboard");
    assert(extension && extension.extensionPath === path.join(root, "extension"));
    await extension.activate();
    const { AgentClient } = require(path.join(root, "extension", "out", "agentClient.js"));
    // Activation registers commands immediately, even while the native agent
    // is preparing its first ledger. Do not retry authentication failures.
    const settledBy = Date.now() + 30000;
    const descriptor = path.join(process.env.CODEX_HOME, ".codex-usage", "agent.json");
    while (!fs.existsSync(descriptor)) {
      assert(Date.now() < settledBy, "synthetic collector did not publish its descriptor");
      await new Promise(resolve => setTimeout(resolve, 50));
    }
    const client = await AgentClient.discover();
    const get = AgentClient.prototype.get;
    const reports = [];
    AgentClient.prototype.get = async function (url) {
      const result = await get.call(this, url);
      if (url.startsWith('/v1/report?')) {
        publishSignal(path.join(root, 'last-report.json'), JSON.stringify({
          speed: result.speed_navigation, breakdown: result.breakdown_navigation, allowance: result.allowance_navigation,
        }));
        const query = new URLSearchParams(url.split('?')[1]);
        reports.push({ history_mode: query.get('allowance_history'),
          allowance_action: query.has('allowance_action') ? JSON.parse(query.get('allowance_action')) : null,
          deferred: result.allowance_navigation?.deferred === true });
        publishSignal(path.join(root, 'report-requests.json'), JSON.stringify(reports));
      }
      return result;
    };
    restoreClient = () => { AgentClient.prototype.get = get; };
    while ((await client.get("/v1/status")).capture_running) {
      assert(Date.now() < settledBy, "synthetic startup capture did not settle");
      await new Promise(resolve => setTimeout(resolve, 100));
    }
    await vscode.commands.executeCommand("codexUsage.openDashboard");
    assert(panel && panel.webview.html.includes("Usage &amp; Allowance Breakdown"));
    assert.equal(options.enableScripts, false);
    assert.deepEqual(options.localResourceRoots, []);
    assert(options.enableCommandUris.includes("codexUsage.navigateBreakdown"));
    assert(!panel.webview.html.includes("<script"));
    assert(panel.webview.html.includes("default-src &#39;none&#39;"));
    const before = panel.webview.html;
    const match = before.match(/command:codexUsage.navigateBreakdown\?([^"<]+)/);
    const args = JSON.parse(decodeURIComponent(match[1]))[0];
    for (const bad of [{ ...args, scope: "stale" }, { ...args, extra: 1 },
      { ...args, state: { ...args.state, day: "2099-01-01" } },
      { ...args, state: { ...args.state, detail: "project:foreign" } }]) {
      await vscode.commands.executeCommand("codexUsage.navigateBreakdown", bad);
      assert.equal(panel.webview.html, before);
    }
    evidence.script_disabled = true;
    evidence.strict_host_validation = true;
    publishSignal(path.join(root, "ready.json"), JSON.stringify(evidence));
    const deadline = Date.now() + 180000;
    const themeSerials = new Map();
    while (!fs.existsSync(path.join(root, "clicked.json"))) {
      assert(Date.now() < deadline, "rendered breakdown/theme input timed out");
      const requestFile = path.join(root, 'theme-request.json');
      if (fs.existsSync(requestFile)) {
        const request = JSON.parse(fs.readFileSync(requestFile, 'utf8'));
        const phase = request.phase || 'loaded';
        if (request.serial > (themeSerials.get(phase) || 0)) {
          themeSerials.set(phase, request.serial);
          const started = Date.now();
          if (request.editorTheme) await vscode.workspace.getConfiguration('workbench').update('colorTheme', request.editorTheme, vscode.ConfigurationTarget.Global);
          if (request.theme) await vscode.workspace.getConfiguration('codexUsage').update('theme', request.theme, vscode.ConfigurationTarget.Global);
          const theme = vscode.workspace.getConfiguration('codexUsage').get('theme');
          while (!panel.webview.html.includes(`data-codex-theme="${theme}"`) || !panel.webview.html.includes('Usage &amp; Allowance Breakdown')) await new Promise(resolve => setTimeout(resolve, 10));
          publishSignal(path.join(root, 'theme-assigned.json'), JSON.stringify({ phase, serial: request.serial, theme, started, assigned: Date.now() }));
        }
      }
      await new Promise(resolve => setTimeout(resolve, 100));
    }
    evidence.rendered_input = JSON.parse(fs.readFileSync(path.join(root, "clicked.json"), "utf8"));
    assert(evidence.rendered_input.length >= 10);
    evidence.no_capture_command = true;
    evidence.startup_capture = "Normal bundled collector startup; synthetic-only RPC override, settled before rendered scope";
    evidence.no_scripts_or_csp_relaxation = true;
  } catch (error) {
    publishSignal(path.join(root, "failure.txt"), error.stack || String(error));
    throw error;
  } finally {
    restoreClient?.();
    Module._load = originalLoad;
    panel?.dispose();
    await require(path.join(root, "extension", "out", "extension.js")).deactivate();
  }
  publishSignal(path.join(root, "host-evidence.json"), JSON.stringify(evidence, null, 2));
};
