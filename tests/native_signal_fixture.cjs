// Run the disposable host's real file handoff, not a VS Code or timing gate.
// Stop mid-write to observe exactly what the Python reader could open.
const fs = require("node:fs");
const path = require("node:path");
const Module = require("node:module");
const assert = require("node:assert/strict");
const [root, fault] = process.argv.slice(2);
const extensionPath = path.join(root, "extension");
const assigned = path.join(root, "theme-assigned.json");
process.env.CODEX_SPEED_ACCEPTANCE_ROOT = root;
process.env.CODEX_HOME = path.join(root, "codex");
const observations = [];
const observe = () => observations.push(fs.existsSync(assigned) ? fs.readFileSync(assigned, "utf8") : null);
const files = {
  ...fs,
  writeFileSync(file, value, options) {
    if (!file.startsWith(assigned)) return fs.writeFileSync(file, value, options);
    const fd = fs.openSync(file, options?.flag ?? "w", options?.mode);
    try {
      observe();
      fs.writeSync(fd, value.slice(0, 1));
      observe();
      if (fault === "write") throw new Error("injected write failure");
      fs.writeSync(fd, value.slice(1));
    } finally {
      fs.closeSync(fd);
    }
    fs.writeFileSync(path.join(root, "clicked.json"), JSON.stringify(Array(21).fill({})));
  },
  renameSync(from, to) {
    if (to === assigned && fault === "rename") throw new Error("injected rename failure");
    fs.renameSync(from, to);
  },
};

const action = encodeURIComponent(JSON.stringify([{scope: "test", state: {}}]));
const html = 'Usage &amp; Allowance Breakdown default-src &#39;none&#39; data-codex-theme="night" ' +
  'href="command:codexUsage.navigateBreakdown?' + action + '"';
const vscode = {
  window: {createWebviewPanel: () => ({webview: {html}, dispose() {}})},
  extensions: {getExtension: () => ({extensionPath, async activate() {}})},
  workspace: {getConfiguration: () => ({get: () => "night"})},
  commands: {async executeCommand(name) {
    if (name !== "codexUsage.openDashboard") return;
    const api = Module.createRequire(path.join(extensionPath, "out/extension.js"))("vscode");
    api.window.createWebviewPanel(null, null, null, {
      enableScripts: false, localResourceRoots: [], enableCommandUris: ["codexUsage.navigateBreakdown"],
    });
  }},
};
class AgentClient {
  static async discover() { return new AgentClient(); }
  async get() { return {capture_running: false}; }
}
const load = Module._load;
Module._load = function (name, ...args) {
  if (name === "vscode") return vscode;
  if (name === "node:fs") return files;
  if (name === path.join(extensionPath, "out/agentClient.js")) return {AgentClient};
  if (name === path.join(extensionPath, "out/extension.js")) return {async deactivate() {}};
  return load.call(this, name, ...args);
};
async function exercise() {
  const host = require(path.resolve("scripts/vscode_breakdown_acceptance.js"));
  const state = path.join(process.env.CODEX_HOME, ".codex-usage");
  fs.mkdirSync(state, { recursive: true });
  fs.writeFileSync(path.join(state, "agent.json"), "{}");
  fs.writeFileSync(path.join(root, "theme-request.json"), JSON.stringify({serial: 1}));
  if (fault === "ok") await host.run();
  else await assert.rejects(host.run(), new RegExp("injected " + fault + " failure"));
  console.log(JSON.stringify(observations));
}
exercise().catch(error => { console.error(error); process.exitCode = 1; });
