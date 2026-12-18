const assert = require("node:assert/strict");
const { EventEmitter } = require("node:events");
const fs = require("node:fs/promises");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { AgentClient, AgentIncompatibleError, AgentUnavailableError, samePath } = require("../out/agentClient");
const { AgentSupervisor } = require("../out/agentSupervisor");

const capability = "physical-lineage-accounting-v2";
const health = { ok: true, api_version: 1, capabilities: [capability] };

test("managed macOS system aliases match canonical homes but not arbitrary path suffixes", () => {
  for (const folder of ["tmp", "var"]) {
    assert(samePath(`/${folder}/home`, `/private/${folder}/home`, "darwin"));
    assert(!samePath(`/${folder}x/home`, `/private/${folder}x/home`, "darwin"));
    assert(!samePath(`/${folder}/home`, `/private/${folder}/home`, "linux"));
  }
});

async function fixture(context, payload, respond) {
  const home = await fs.mkdtemp(path.join(os.tmpdir(), "accounting-compatibility-"));
  const descriptorPath = path.join(home, ".codex-usage", "agent.json");
  await fs.mkdir(path.dirname(descriptorPath));
  const calls = [];
  const server = http.createServer((request, response) => {
    calls.push({ method: request.method, path: request.url, token: request.headers.authorization });
    response.setHeader("Content-Type", "application/json");
    if (respond && request.url !== "/v1/health") return respond(request, response);
    response.end(JSON.stringify(request.url === "/v1/health" ? payload : { ready: true }));
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  const descriptor = {
    pid: process.pid, api_version: 1, port: server.address().port,
    token: "f".repeat(40), codex_home: home,
    // Descriptor metadata must never substitute for runtime health.
    capabilities: [capability],
  };
  await fs.writeFile(descriptorPath, JSON.stringify(descriptor));
  const close = async () => {
    if (server.listening) {
      server.closeAllConnections();
      await new Promise(resolve => server.close(resolve));
    }
  };
  context.after(async () => {
    await close();
    await fs.rm(home, { recursive: true, force: true });
  });
  return { home, descriptorPath, descriptor, calls, close };
}

test("Python background descriptors accept a null parent without granting transient ownership", async context => {
  const instance = await fixture(context, health);
  await fs.writeFile(instance.descriptorPath, JSON.stringify({
    ...instance.descriptor, process_owner: "background", parent_pid: null, launch_id: null,
  }));
  const supervisor = new AgentSupervisor({
    settingsFile: path.join(instance.home, "settings.json"),
    getCodexHome: async () => instance.home,
    resolveExecutable: async () => assert.fail("must not resolve a fallback executable"),
    spawn: () => assert.fail("must not spawn collector or settings controls"),
  });
  const client = await supervisor.acquire();
  assert.equal(client.processOwner, "background");
  assert.equal(client.isTransientOwnedBy(process.pid, "a".repeat(48)), false);
  assert.equal(await supervisor.stopManagedAgent(), false);
  assert.deepEqual(instance.calls.map(call => call.path), ["/v1/health"]);
});

for (const [kind, metadata] of [
  ["explicit unknown owner", { process_owner: "unknown", parent_pid: null, launch_id: null }],
  ["older transient without a launch ID", { process_owner: "transient", parent_pid: process.pid }],
  ["transient from another window", { process_owner: "transient", parent_pid: process.pid, launch_id: "a".repeat(48) }],
]) {
  test(`compatible Python ${kind} can serve status without granting handoff or shutdown`, async context => {
    const payload = { ...health };
    const { home, descriptor, descriptorPath, calls } = await fixture(context, payload);
    payload.status = { agent_pid: process.pid, codex_home: home, coverage: {}, ledger_revision: 7 };
    await fs.writeFile(descriptorPath, JSON.stringify({ ...descriptor, ...metadata }));
    const supervisor = new AgentSupervisor({
      settingsFile: path.join(home, "settings.json"),
      getCodexHome: async () => home,
      resolveExecutable: async () => assert.fail("no controls for a foreign collector"),
    });
    supervisor.legacyServiceStatus = async () => ({ supported: true, installed: true, recognized: true, detail: "" });
    const client = await supervisor.acquire();
    assert.deepEqual(client.takeHealthStatus(), payload.status);
    assert.equal(await supervisor.stopManagedAgent(), false);
    await assert.rejects(supervisor.handoffLegacyService(), /another client/);
    assert.deepEqual(calls.map(call => call.path), ["/v1/health", "/v1/health"]);
  });
}

for (const status of [{ agent_pid: process.pid + 1 }, { codex_home: "different-home" }]) {
  test(`authenticated health with a mismatched ${Object.keys(status)[0]} blocks launch`, async context => {
    const { home } = await fixture(context, { ...health, status });
    const supervisor = new AgentSupervisor({
      settingsFile: path.join(home, "settings.json"),
      getCodexHome: async () => home,
      resolveExecutable: async () => assert.fail("must not mutate settings or start a second collector"),
    });
    await assert.rejects(supervisor.acquire(), /does not match its descriptor/);
  });
}

for (const [name, ownership] of [
  ["null transient parent", { process_owner: "transient", parent_pid: null }],
  ["omitted transient parent", { process_owner: "transient" }],
  ["string background parent", { process_owner: "background", parent_pid: "123" }],
  ["boolean background parent", { process_owner: "background", parent_pid: false }],
  ["nonpositive transient parent", { process_owner: "transient", parent_pid: 0 }],
  ["fractional transient parent", { process_owner: "transient", parent_pid: 1.5 }],
  ["nonempty background parent", { process_owner: "background", parent_pid: process.pid }],
]) {
  test(`discovery rejects ${name} before health or ownership adoption`, async context => {
    const instance = await fixture(context, health);
    await fs.writeFile(instance.descriptorPath, JSON.stringify({ ...instance.descriptor, ...ownership }));
    await assert.rejects(AgentClient.discoverAt(instance.home), AgentUnavailableError);
    assert.deepEqual(instance.calls, []);
  });
}

for (const [name, capabilities] of [
  ["missing", undefined], ["null", null], ["empty", []],
  ["wrong version", ["physical-lineage-accounting-v0"]],
  ["pre-fence preview", ["physical-lineage-accounting-v1"]],
  ["string", capability], ["object", { [capability]: true }],
  ["mixed types", [capability, 1]],
]) {
  test(`discovery refuses ${name} accounting capability without treating it as unavailable`, async context => {
    const { home, calls } = await fixture(context, { ...health, capabilities });
    await assert.rejects(AgentClient.discoverAt(home), error => {
      assert(error instanceof AgentIncompatibleError);
      assert(!(error instanceof AgentUnavailableError));
      assert.match(error.message, /accounting/i);
      return true;
    });
    assert.deepEqual(calls.map(call => call.path), ["/v1/health"]);
  });
}

test("a healthy different API is incompatible, not a reason to start another writer", async context => {
  const { home } = await fixture(context, { ...health, api_version: 2 });
  await assert.rejects(AgentClient.discoverAt(home), error => error instanceof AgentIncompatibleError);
});

for (const mismatch of ["capability", "descriptor API"]) {
  test(`real discovery propagates ${mismatch} incompatibility through supervisor without controls`, async context => {
    const instance = await fixture(context, mismatch === "capability" ? { ok: true, api_version: 1 } : health);
    if (mismatch === "descriptor API") {
      await fs.writeFile(instance.descriptorPath, JSON.stringify({ ...instance.descriptor, api_version: 2 }));
    }
    const supervisor = new AgentSupervisor({
      settingsFile: path.join(instance.home, "settings.json"),
      getCodexHome: async () => instance.home,
      resolveExecutable: async () => assert.fail("must not resolve executable"),
      spawn: () => assert.fail("must not spawn settings or collector controls"),
    });
    await assert.rejects(supervisor.acquire(), AgentIncompatibleError);
    assert.deepEqual(instance.calls.map(call => call.path), mismatch === "capability" ? ["/v1/health"] : []);
  });
}

test("health readiness must be the boolean true", async context => {
  const { home } = await fixture(context, { ...health, ok: "true" });
  await assert.rejects(AgentClient.discoverAt(home), AgentUnavailableError);
});

test("failed descriptor refresh never adopts the incompatible collector for later writes", async context => {
  const current = await fixture(context, health);
  const replacement = await fixture(context, { ok: true, api_version: 1 });
  const client = await AgentClient.discoverAt(current.home);
  const currentIdentity = client.dashboardIdentity();
  await current.close();
  await fs.writeFile(current.descriptorPath, JSON.stringify({
    ...replacement.descriptor, codex_home: current.home, pid: process.pid + 1,
  }));

  await assert.rejects(client.get("/v1/status"), error => error instanceof AgentIncompatibleError);
  assert.notEqual(client.dashboardIdentity(), currentIdentity);
  assert.equal(client.processId, process.pid);
  await assert.rejects(client.post("/v1/capture"), AgentUnavailableError);
  assert.deepEqual(replacement.calls.map(call => call.path), ["/v1/health"]);
  assert.equal(replacement.calls[0].token, `Bearer ${replacement.descriptor.token}`);
  assert.equal(client.descriptor.port, current.descriptor.port);
  await assert.rejects(client.get("/v1/status"), AgentIncompatibleError);
  assert.deepEqual(replacement.calls.map(call => call.path), ["/v1/health", "/v1/health"]);
});

for (const failure of ["transport", "malformed health", "malformed descriptor", "descriptor API"]) {
  test(`failed refresh with ${failure} preserves the last verified descriptor`, async context => {
    const current = await fixture(context, health);
    const replacement = await fixture(context, failure === "malformed health" ? null : health);
    const client = await AgentClient.discoverAt(current.home);
    await current.close();
    if (failure === "transport") await replacement.close();
    await fs.writeFile(current.descriptorPath, JSON.stringify({
      ...replacement.descriptor, codex_home: current.home,
      pid: failure === "malformed descriptor" ? -1 : process.pid + 1,
      api_version: failure === "descriptor API" ? 2 : 1,
    }));
    const ErrorType = failure === "descriptor API" ? AgentIncompatibleError : AgentUnavailableError;
    await assert.rejects(client.get("/v1/status"), ErrorType);
    assert.equal(client.processId, process.pid);
    assert.equal(client.descriptor.port, current.descriptor.port);
    await assert.rejects(client.post("/v1/capture"), /identity changed before the write/);
    assert(replacement.calls.every(call => call.path === "/v1/health"));
  });
}

test("a handoff status read cannot follow a replacement or post a capture to it", async context => {
  const current = await fixture(context, health);
  const replacement = await fixture(context, health);
  const client = await AgentClient.discoverAt(current.home);
  await current.close();
  await fs.writeFile(current.descriptorPath, JSON.stringify({
    ...replacement.descriptor, codex_home: current.home,
  }));
  await assert.rejects(client.get("/v1/status", { retry: false, timeoutMs: 500 }), AgentUnavailableError);
  assert.equal(client.descriptor.port, current.descriptor.port);
  assert.deepEqual(replacement.calls, []);
});

test("a stale transient descriptor cannot grant service retirement and can yield to the bundled launch", async context => {
  const old = await fixture(context, health);
  const ready = await fixture(context, health);
  await fs.writeFile(old.descriptorPath, JSON.stringify({
    ...old.descriptor, process_owner: "transient", parent_pid: process.pid, launch_id: null,
  }));
  await old.close();
  const calls = [];
  const supervisor = new AgentSupervisor({
    settingsFile: path.join(old.home, "settings.json"),
    getCodexHome: async () => old.home,
    resolveExecutable: async () => "mock-collector",
    spawn(_command, args) {
      calls.push(args[2]);
      const child = new EventEmitter();
      child.unref = () => {};
      if (args.includes("--set-codex-home")) queueMicrotask(() => child.emit("close", 0));
      else {
        assert(args.includes("--parent-pid"));
        require("node:fs").writeFileSync(old.descriptorPath, JSON.stringify({
          ...ready.descriptor, codex_home: old.home, process_owner: "transient",
          parent_pid: process.pid, launch_id: args.at(-1),
        }));
      }
      return child;
    },
  });
  supervisor.legacyServiceStatus = async () => ({ supported: true, installed: true, recognized: true, detail: "" });
  await assert.rejects(supervisor.handoffLegacyService(), /verify the collector/);
  assert.deepEqual(calls, []);
  const client = await supervisor.acquire();
  assert.equal(supervisor.managedClient, client);
  assert.deepEqual(calls, ["--parent-pid"]);
  assert.deepEqual(ready.calls.map(call => call.path), ["/v1/health"]);
});

test("a partial handoff capture response is bounded and never replayed", { timeout: 3_000 }, async context => {
  const current = await fixture(context, health, (_request, response) => {
    response.write("{");
    const timer = setInterval(() => response.write(" "), 10);
    response.on("close", () => clearInterval(timer));
  });
  const client = await AgentClient.discoverAt(current.home);
  await assert.rejects(client.post("/v1/capture", {}, 200), /timed out/);
  assert.deepEqual(current.calls.map(call => call.path), ["/v1/health", "/v1/capture"]);
});
