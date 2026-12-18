const assert = require("node:assert/strict");
const Module = require("node:module");
const test = require("node:test");

// Hold the supervisor's first result, but exercise the shipped registration,
// confirmation, status polling and deactivation code.
async function activate(context) {
  const commands = new Map();
  const status = { show() {} };
  const calls = [];
  let tick, finish, fail;
  const waiting = new Promise((resolve, reject) => { finish = resolve; fail = reject; });
  class Supervisor {
    async currentCodexHome() { return "synthetic-home"; }
    acquire(interactive) {
      calls.push(["acquire", interactive]);
      return waiting;
    }
    async legacyServiceStatus() {
      calls.push(["inspect"]);
      return { supported: true, installed: true, recognized: true, detail: "" };
    }
    async handoffLegacyService() { calls.push(["remove"]); }
    async stopManagedAgent(closing) { calls.push(["stop", closing]); }
  }
  const api = {
    StatusBarAlignment: { Right: 1 },
    commands: { registerCommand(name, command) { commands.set(name, command); return {}; } },
    window: {
      createOutputChannel: () => ({ appendLine(value) { calls.push(["log", value]); } }),
      createStatusBarItem: () => status,
      async showWarningMessage(_message, options) { calls.push(["confirm", options.modal]); },
      async showErrorMessage(value) { calls.push(["error", value]); },
    },
    workspace: { onDidChangeConfiguration: () => ({}) },
  };
  const target = require.resolve("../out/extension");
  delete require.cache[target];
  const load = Module._load;
  context.mock.method(Module, "_load", function (name, parent, ...rest) {
    if (name === "vscode") return api;
    if (name === "./agentSupervisor") return { AgentSupervisor: Supervisor };
    return load.call(this, name, parent, ...rest);
  });
  context.mock.method(global, "setInterval", callback => { tick = callback; return 0; });
  const extension = require(target);
  let stopped = false;
  const stop = async () => {
    if (!stopped) await extension.deactivate();
    stopped = true;
  };
  context.after(async () => {
    await stop();
    delete require.cache[target];
  });
  const settle = () => new Promise(resolve => setImmediate(resolve));
  await Promise.race([
    extension.activate({ subscriptions: [], extensionUri: { fsPath: "synthetic-extension" } }),
    settle().then(() => { throw new Error("Activation blocked on collector readiness"); }),
  ]);
  return { commands, status, calls, tick, finish, fail, stop, settle };
}

test("activation stays responsive through adoption and service cancellation never grants removal", async context => {
  const host = await activate(context);
  assert(host.commands.has("codexUsage.openDashboard"));
  assert.match(host.status.tooltip, /back up and verify/);
  host.tick();
  host.tick();
  await host.commands.get("codexUsage.handoffLegacyService")();
  assert.deepEqual(host.calls, [["acquire", false], ["inspect"], ["confirm", true]]);
  host.finish({
    takeHealthStatus: () => ({
      ledger_revision: 31, coverage: { pending_files: 1, stale_sources: 0 }, last_capture_at: "",
    }),
  });
  await host.settle();
  assert.match(host.status.tooltip, /Ledger revision 31/);
});

test("a failed initial upgrade leaves the action visible without a background modal", async context => {
  const host = await activate(context);
  host.fail(new Error("Keep the ledger and recovery snapshot."));
  await host.settle();
  assert.match(host.status.text, /Unavailable/);
  assert.match(host.status.tooltip, /recovery snapshot/);
  assert.deepEqual(host.calls.map(call => call[0]), ["acquire", "log"]);
});

test("deactivation ignores a late startup reply", async context => {
  const host = await activate(context);
  const before = host.status.text;
  await host.stop();
  host.fail(new Error("late startup result"));
  await host.settle();
  assert.equal(host.status.text, before);
  assert.deepEqual(host.calls, [["acquire", false], ["stop", true]]);
});
