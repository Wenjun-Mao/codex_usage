const assert = require("node:assert/strict");
const { EventEmitter } = require("node:events");
const path = require("node:path");
const test = require("node:test");
const { AgentUnavailableError } = require("../out/agentClient");
const { AgentSupervisor } = require("../out/agentSupervisor");

// No executable, OS registration or real clock sleeps. Close events model
// release of the child process, independently of the descriptor's lifetime.
function fixture() {
  const home = path.resolve("synthetic-home");
  const state = {
    home, elapsed: 0, launches: [], commands: [], arguments: [], requests: [], registered: true,
    client: undefined, onLaunch: () => {}, onSleep: () => {},
  };
  const supervisor = new AgentSupervisor({
    settingsFile: path.resolve("synthetic-settings.json"),
    getCodexHome: async () => state.home,
    resolveExecutable: async () => state.resolve ? state.resolve() : "synthetic-agent",
    parentPid: 123,
    createLaunchId: () => String(state.launches.length + 1).padStart(48, "0"),
    discover: async () => {
      if (state.onDiscover) return state.onDiscover();
      if (!state.client) throw new AgentUnavailableError("stale descriptor");
      return state.client;
    },
    sleep: async ms => {
      state.elapsed += ms;
      await state.onSleep();
    },
    spawn(_command, args) {
      const child = new EventEmitter();
      child.stdout = new EventEmitter();
      child.stderr = new EventEmitter();
      child.unref = () => {};
      const command = args[2] === "--expected-codex-home" ? args[4] : args[2];
      state.commands.push(command);
      state.arguments.push(args);
      if (command === "--parent-pid") {
        const id = args.at(-1);
        const launch = {
          id, child,
          exit(code, stderr = "") {
            child.stderr.emit("data", Buffer.from(stderr));
            child.emit("close", code);
          },
          ready() { state.client = collector(id); },
        };
        state.launches.push(launch);
        queueMicrotask(() => state.onLaunch(launch));
      } else {
        queueMicrotask(() => {
          if (state.control) return state.control(command, child);
          if (command === "--uninstall-service") state.registered = false;
          if (command === "--service-status") {
            child.stdout.emit("data", Buffer.from(JSON.stringify({
              supported: true, installed: state.registered, recognized: state.registered, detail: "",
            })));
          }
          child.emit("close", 0);
        });
      }
      return child;
    },
  });
  function collector(id) {
    return {
      processOwner: "transient",
      isSameAgent(other) { return this === other; },
      isTransientOwnedBy: (parent, launch) => parent === 123 && launch === id,
      get: async () => ({ codex_home: home, ledger_revision: 10 }),
      post: async url => {
        state.requests.push(url);
        if (url === "/v1/shutdown") {
          state.client = undefined;
          state.launches.at(-1).exit(0);
        }
        return { outcome: "success" };
      },
    };
  }
  return { state, supervisor, collector };
}

test("activation, dashboard and polling share one launch throughout backup and verification", async () => {
  const { state, supervisor } = fixture();
  state.onSleep = () => {
    if (state.elapsed > 320_000) state.launches[0].ready();
  };
  const results = await Promise.all([supervisor.acquire(false), supervisor.acquire(), supervisor.acquire(false)]);
  assert(results.every(client => client === state.client));
  assert.deepEqual(state.commands, ["--parent-pid"]);
  assert.equal(await supervisor.stopManagedAgent(), true);
  assert.deepEqual(state.requests, ["/v1/shutdown"]);
});

test("a bounded startup timeout keeps the original launch for late authenticated ownership", async () => {
  const { state, supervisor } = fixture();
  await assert.rejects(supervisor.acquire(), /backup may still be running/);
  assert(state.elapsed >= 300_000 && state.elapsed <= 601_000);
  const expired = state.elapsed;
  await assert.rejects(supervisor.acquire(false), /backup may still be running/);
  await assert.rejects(supervisor.acquire(), /backup may still be running/);
  await assert.rejects(supervisor.configureCodexHome("elsewhere"), /finish before changing/);
  await assert.rejects(supervisor.handoffLegacyService(), /finish starting before handoff/);
  assert.equal(state.elapsed, expired);
  assert.deepEqual(state.commands, ["--parent-pid", "--service-status"]);
  state.launches[0].ready();
  assert.equal(await supervisor.acquire(false), state.client);
  assert.equal(await supervisor.stopManagedAgent(), true);
});

for (const code of [1, 2]) {
  test(`an early exit ${code} with no lock proof stops promptly and requires explicit retry`, async () => {
    const { state, supervisor } = fixture();
    state.onLaunch = launch => launch.exit(code, "backup failed near private-fixture.jsonl");
    const check = error => {
      assert.match(error.message, /exited before.*disk space/);
      assert.doesNotMatch(error.message, /private-fixture/);
      return true;
    };
    await assert.rejects(supervisor.acquire(false), check);
    await assert.rejects(supervisor.acquire(false), check);
    assert.equal(state.launches.length, 1);
    assert(state.elapsed < 1_000);
    state.onLaunch = launch => launch.ready();
    assert.equal(await supervisor.acquire(), state.client);
    assert.equal(state.launches.length, 2);
  });
}

test("a retiring writer can drain its lock before a fresh launch without replaying settings", async () => {
  const { state, supervisor } = fixture();
  state.onLaunch = launch => {
    if (state.elapsed < 5_000) launch.exit(2, "Codex Usage agent is already running for synthetic-home");
    else launch.ready();
  };
  const client = await supervisor.acquire();
  assert.equal(client, state.client);
  assert.equal(state.launches.length, 3);
  assert.equal(new Set(state.launches.map(launch => launch.id)).size, 3);
  assert(!state.commands.includes("--set-codex-home"));
  for (const args of state.arguments) {
    assert.equal(args[args.indexOf("--expected-codex-home") + 1], state.home);
  }
  assert.equal(await supervisor.stopManagedAgent(), true);
});

test("a concurrent collector wins discovery during lock backoff without shutdown or service mutation", async () => {
  const { state, supervisor, collector } = fixture();
  state.onLaunch = launch => launch.exit(2, "Codex Usage agent is already running for synthetic-home");
  state.onSleep = () => { state.client = collector("other"); };
  assert.equal(await supervisor.acquire(), state.client);
  assert.equal(await supervisor.stopManagedAgent(), false);
  assert.deepEqual(state.commands, ["--parent-pid"]);
  assert.deepEqual(state.requests, []);
});

test("persistent lock contention has a separate short bound and does not retire a service", async () => {
  const { state, supervisor } = fixture();
  state.onLaunch = launch => launch.exit(2, "Codex Usage agent is already running for synthetic-home");
  await assert.rejects(supervisor.acquire(), /ledger lock.*Retire Legacy Background Service/);
  assert.equal(state.launches.length, 4);
  assert(state.elapsed < 30_000);
  assert.equal(state.registered, true);
  assert.deepEqual(state.requests, []);
});

test("a different selected home stops lock retries before the next launch", async () => {
  const { state, supervisor } = fixture();
  state.onLaunch = launch => launch.exit(2, "Codex Usage agent is already running for synthetic-home");
  state.onSleep = () => { state.home = path.resolve("other-home"); };
  await assert.rejects(supervisor.acquire(), /CODEX_HOME changed/);
  assert.deepEqual(state.commands, ["--parent-pid"]);
});

test("automatic startup cannot replay a stale home selection", async () => {
  const { state, supervisor } = fixture();
  state.resolve = () => {
    state.home = path.resolve("newer-selection");
    return "synthetic-agent";
  };
  await assert.rejects(supervisor.acquire(false), /CODEX_HOME changed/);
  assert.deepEqual(state.commands, []);
  assert.deepEqual(state.requests, []);
});

test("supervisor expands tilde before setup, selection checks and launch", async context => {
  const fs = require("node:fs/promises");
  const profile = await fs.mkdtemp(path.join(require("node:os").tmpdir(), "codex-usage-home-"));
  const key = process.platform === "win32" ? "USERPROFILE" : "HOME";
  const previous = process.env[key];
  process.env[key] = profile;
  context.after(async () => {
    if (previous === undefined) delete process.env[key];
    else process.env[key] = previous;
    await fs.rm(profile, { recursive: true, force: true });
  });
  const { state, supervisor } = fixture();
  state.home = "~/first";
  const first = path.join(profile, "first");
  const second = path.join(profile, "second");
  assert.equal(await supervisor.currentCodexHome(), first);
  state.control = (command, child) => {
    assert.equal(command, "--set-codex-home");
    state.home = "~" + path.sep + "second";
    child.emit("close", 0);
  };
  state.onLaunch = launch => launch.ready();
  await supervisor.configureCodexHome("~/second", "~" + path.sep + "first");
  assert.deepEqual(state.arguments[0].slice(2), ["--expected-codex-home", first, "--set-codex-home", second]);
  const launch = state.arguments[1];
  assert.equal(launch[launch.indexOf("--expected-codex-home") + 1], second);
  assert.equal(await supervisor.acquire(), state.client);
});

test("native refusal after a concurrent home switch never falls back to unguarded startup", async () => {
  const { state, supervisor } = fixture();
  const original = state.home;
  state.onLaunch = launch => {
    state.home = path.resolve("newer-selection");
    launch.exit(1, "Error: CODEX_HOME changed; private details");
  };
  await assert.rejects(supervisor.acquire(false), error => {
    assert.match(error.message, /settings changed or are busy/);
    assert(!error.message.includes("private details"));
    return true;
  });
  assert.deepEqual(state.commands, ["--parent-pid"]);
  const args = state.arguments[0];
  assert.equal(args[args.indexOf("--expected-codex-home") + 1], original);
  assert.equal(supervisor.managedClient, undefined);
});

test("stale setup and service confirmations cannot change the new selection", async () => {
  const { state, supervisor } = fixture();
  const expected = await supervisor.currentCodexHome();
  state.home = path.resolve("selection-from-another-window");
  await assert.rejects(supervisor.configureCodexHome("other", expected), /change interrupted/);
  await assert.rejects(supervisor.handoffLegacyService(expected), /change interrupted/);
  assert.deepEqual(state.commands, []);
  assert.deepEqual(state.requests, []);
  assert.equal(state.registered, true);
});

test("a selection change during discovery invalidates the previous healthy collector", async () => {
  const { state, supervisor, collector } = fixture();
  state.onDiscover = async () => {
    state.home = path.resolve("newer-selection");
    return collector("foreign");
  };
  await assert.rejects(supervisor.acquire(false), /change interrupted/);
  assert.deepEqual(state.commands, []);
  assert.equal(supervisor.managedClient, undefined);
});

test("deactivation during validation cannot spawn a late collector", async () => {
  const { state, supervisor } = fixture();
  let complete;
  state.resolve = () => new Promise(resolve => { complete = () => resolve("synthetic-agent"); });
  const pending = supervisor.acquire();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(await supervisor.stopManagedAgent(true), false);
  complete();
  await assert.rejects(pending, /closing/);
  await assert.rejects(supervisor.acquire(), /closing/);
  assert.deepEqual(state.commands, []);
});

test("deactivation during lock backoff never retries the old owner", async () => {
  const { state, supervisor } = fixture();
  state.onLaunch = launch => launch.exit(2, "Codex Usage agent is already running for synthetic-home");
  state.onSleep = () => supervisor.stopManagedAgent(true);
  await assert.rejects(supervisor.acquire(), /closing/);
  assert.equal(state.launches.length, 1);
  assert.deepEqual(state.requests, []);
});

test("an owned shutdown awaits the child even after HTTP is unavailable", async () => {
  const { state, supervisor } = fixture();
  state.onLaunch = launch => launch.ready();
  const owned = await supervisor.acquire();
  const start = state.elapsed;
  owned.post = async url => {
    assert.equal(url, "/v1/shutdown");
    state.client = undefined;
  };
  state.onSleep = () => {
    if (state.elapsed - start >= 1_500) state.launches[0].exit(0);
  };
  assert.equal(await supervisor.stopManagedAgent(), true);
  assert.equal(state.elapsed - start, 1_500);
});

test("ownership replacement during service preflight preserves the registration", async () => {
  const { state, supervisor, collector } = fixture();
  const background = collector("old");
  background.processOwner = "background";
  state.client = background;
  background.get = async () => {
    state.client = collector("foreign");
    return { codex_home: state.home, ledger_revision: 8 };
  };
  await assert.rejects(supervisor.handoffLegacyService(), /ownership changed/);
  assert.deepEqual(state.commands, ["--service-status"]);
  assert.equal(state.registered, true);
  assert.deepEqual(state.requests, []);
});

test("a confirmed handoff can wait for one long upgrade without a concurrent launch", async () => {
  const { state, supervisor } = fixture();
  let concurrent;
  state.onSleep = async () => {
    if (!concurrent) {
      concurrent = Promise.all([
        assert.rejects(supervisor.acquire(), /current collector change/),
        assert.rejects(supervisor.handoffLegacyService(), /already in progress/),
        assert.rejects(supervisor.configureCodexHome("elsewhere"), /already in progress/),
      ]);
      await concurrent;
    }
    if (state.elapsed > 200_000) state.launches[0].ready();
  };
  const result = await supervisor.handoffLegacyService();
  assert.deepEqual(result, { ledgerRevision: 10, codexHome: state.home });
  assert.deepEqual(state.commands, [
    "--service-status", "--uninstall-service", "--service-status", "--parent-pid",
  ]);
  assert.deepEqual(state.arguments[1].slice(2), ["--expected-codex-home", state.home, "--uninstall-service"]);
  assert.deepEqual(state.requests, ["/v1/capture"]);
});

test("a late replacement cannot complete handoff after an apparently successful capture", async () => {
  const { state, supervisor, collector } = fixture();
  state.onLaunch = launch => launch.ready();
  const client = await supervisor.acquire();
  client.post = async url => {
    state.requests.push(url);
    state.client = collector("replacement");
    return { outcome: "success" };
  };
  await assert.rejects(supervisor.handoffLegacyService(), /ownership changed during the first capture/);
  assert.equal(await supervisor.stopManagedAgent(), false);
  assert.deepEqual(state.requests, ["/v1/capture"]);
});

test("unknown first-capture outcome reports the partial handoff without replay", async () => {
  const { state, supervisor } = fixture();
  state.onLaunch = launch => launch.ready();
  const client = await supervisor.acquire();
  client.post = async (url, _body, deadline) => {
    state.requests.push(url);
    assert(deadline > 0 && deadline <= 300_000);
    throw new AgentUnavailableError("mock reply interrupted");
  };
  await assert.rejects(supervisor.handoffLegacyService(), /service was retired.*could not be confirmed/);
  assert.deepEqual(state.requests, ["/v1/capture"]);
  assert.equal(state.registered, false);
});

test("a timed-out service control cannot overlap another control before the original closes", async context => {
  const { state, supervisor } = fixture();
  let expire, finish;
  context.mock.method(global, "setTimeout", (callback, ms) => {
    assert(ms > 0 && ms < 120_000);
    expire = callback;
    return 0;
  });
  state.control = (_command, child) => { finish = () => child.emit("close", 0); };
  const checking = supervisor.legacyServiceStatus();
  await new Promise(resolve => setImmediate(resolve));
  expire();
  await assert.rejects(checking, /control timed out/);
  await assert.rejects(supervisor.handoffLegacyService(), /previous collector settings or service command/);
  assert.deepEqual(state.commands, ["--service-status"]);
  finish();
  state.control = undefined;
  assert.equal((await supervisor.legacyServiceStatus()).installed, true);
});

test("native verification refusals preserve the recovery action without diagnostic paths", async () => {
  const { state, supervisor } = fixture();
  state.onLaunch = launch => launch.exit(1, "Error: Cannot verify the Codex Usage upgrade.\nCause: private-fixture.jsonl");
  await assert.rejects(supervisor.acquire(), error => {
    assert.match(error.message, /keep the ledger and recovery snapshot.*Do not downgrade or reset/);
    assert(!error.message.includes("private-fixture"));
    return true;
  });
  assert.equal(state.launches.length, 1);
});
