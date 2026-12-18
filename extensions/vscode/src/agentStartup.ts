import { spawn, type ChildProcess, type SpawnOptions } from "child_process";
import { randomBytes } from "crypto";
import { type AgentClient, AgentUnavailableError, samePath } from "./agentClient";

// Native startup may spend five minutes copying a ledger *before* verification.
// Stop waiting, never kill the writer or start over while the child is alive.
const STARTUP_MS = 10 * 60_000;
const CONTROL_MS = 75_000;
const LOCK_RETRY_MS = [1_000, 5_000, 15_000];

export interface AgentStartupOptions {
  settingsFile: string;
  getCodexHome: () => Promise<string>;
  resolveExecutable: () => Promise<string>;
  parentPid?: number;
  spawn?: (command: string, args: readonly string[], options: SpawnOptions) => ChildProcess;
  createLaunchId?: () => string;
  sleep?: (milliseconds: number) => Promise<void>;
}

interface Launch {
  home: string;
  id: string;
  ended?: Error | "locked";
  timedOut?: Error;
}

export class AgentStartupError extends Error {}

export class AgentStartup {
  readonly parentPid: number;
  readonly sleep: (milliseconds: number) => Promise<void>;
  private readonly spawn: NonNullable<AgentStartupOptions["spawn"]>;
  private child?: Launch;
  private controlPending = false;
  private closed = false;

  constructor(private readonly options: AgentStartupOptions) {
    this.parentPid = options.parentPid ?? process.pid;
    this.spawn = options.spawn ?? spawn;
    this.sleep = options.sleep ?? (ms => new Promise(resolve => setTimeout(resolve, ms)));
  }

  get runningHome(): string | undefined {
    return this.child?.ended ? undefined : this.child?.home;
  }

  launchId(home: string): string | undefined {
    return this.child && samePath(home, this.child.home) ? this.child.id : undefined;
  }

  close(): void {
    this.closed = true;
  }

  private checkOpen(): void {
    if (this.closed) throw new Error("The collector supervisor is closing.");
  }

  async control(args: readonly string[], expectedHome?: string): Promise<string> {
    const executable = await this.options.resolveExecutable();
    this.checkOpen();
    if (this.controlPending) throw new Error("Wait for the previous collector settings or service command to finish.");
    const guard = expectedHome === undefined ? [] : ["--expected-codex-home", expectedHome];
    const child = this.spawn(executable, ["--settings-file", this.options.settingsFile, ...guard, ...args], {
      detached: false, stdio: ["ignore", "pipe", "ignore"], windowsHide: true,
    });
    this.controlPending = true;
    return new Promise((resolve, reject) => {
      const stdout = tail(child.stdout);
      // A timed-out uninstall may still complete. Do not repeat or race it.
      const timer = setTimeout(() => {
        unref(child);
        reject(new Error("Collector control timed out. Check the service and CODEX_HOME before retrying."));
      }, CONTROL_MS);
      child.once("error", () => {
        clearTimeout(timer);
        reject(spawnError());
      });
      child.once("close", code => {
        clearTimeout(timer);
        this.controlPending = false;
        if (code === 0) resolve(stdout());
        else if (args[0] === "--set-codex-home") {
          reject(new Error("Cannot configure CODEX_HOME. Check for a change in another window, then choose a local folder containing sessions or archived_sessions."));
        } else {
          reject(new Error("Cannot confirm the legacy service state. Check its registration and permissions before retrying handoff."));
        }
      });
    });
  }

  private async launch(home: string): Promise<Launch> {
    const executable = await this.options.resolveExecutable();
    const selected = (await this.options.getCodexHome()).trim();
    if (!selected || !samePath(selected, home)) {
      throw new Error("CODEX_HOME changed during startup. Check the selected home and reopen the dashboard.");
    }
    this.checkOpen();
    const id = this.options.createLaunchId?.() ?? randomBytes(24).toString("hex");
    const child = this.spawn(executable, [
      "--settings-file", this.options.settingsFile,
      "--parent-pid", String(this.parentPid),
      "--expected-codex-home", home,
      "--launch-id", id,
    ], {
      detached: false, stdio: ["ignore", "ignore", "pipe"], windowsHide: true,
    });
    const launch: Launch = { home, id };
    const stderr = tail(child.stderr);
    child.once("error", () => { launch.ended = spawnError(); });
    child.once("close", code => {
      if (launch.ended) return;
      const detail = stderr();
      // Both released and native foreground collectors use exit 2 for a
      // busy writer. Argument errors also use 2, so require the lock message.
      launch.ended = code === 2 && detail.startsWith("Codex Usage agent is already running for ")
        ? "locked"
        : new AgentStartupError(`The bundled collector exited before it was ready (code ${code ?? "unknown"}). ${failureHint(detail)}`);
    });
    unref(child);
    this.child = launch;
    return launch;
  }

  async start(home: string, discover: (home: string) => Promise<AgentClient>): Promise<AgentClient> {
    if (this.runningHome && !samePath(this.runningHome, home)) {
      throw new Error("Wait for the previous collector to exit before changing CODEX_HOME.");
    }
    let launch = this.child;
    if (!launch || launch.ended) launch = await this.launch(home);
    if (launch.timedOut) throw launch.timedOut;
    const started = performance.now();
    let waited = 0;
    let delay = 125;
    let retries = 0;
    let retryAt: number | undefined;
    for (;;) {
      this.checkOpen();
      try {
        const client = await discover(home);
        this.checkOpen();
        return client;
      } catch (error) {
        if (!(error instanceof AgentUnavailableError)) throw error;
      }
      if (launch.ended instanceof Error) throw launch.ended;
      const elapsed = Math.max(waited, performance.now() - started);
      if (elapsed >= STARTUP_MS) {
        launch.timedOut = new AgentStartupError("Collector startup timed out. A one-time ledger backup may still be running. Keep VS Code open, check free disk space and reopen the dashboard. Do not reset the ledger.");
        throw launch.timedOut;
      }
      if (launch.ended === "locked") {
        if (retries === LOCK_RETRY_MS.length) {
          throw new Error("Another collector holds the ledger lock. Let the other VS Code window finish startup or close it, then reopen the dashboard. For a legacy service, use Retire Legacy Background Service.");
        }
        retryAt ??= elapsed + LOCK_RETRY_MS[retries];
        if (elapsed >= retryAt) {
          launch = await this.launch(home);
          retryAt = undefined;
          retries++;
          delay = 125;
          continue;
        }
      }
      await this.sleep(delay);
      waited += delay;
      delay = Math.min(delay * 2, 1_000);
    }
  }
}

// A diagnostic pipe must not keep the parent of a parent-bound agent alive.
function unref(child: ChildProcess): void {
  child.unref();
  for (const pipe of [child.stdout, child.stderr]) {
    (pipe as { unref?: () => void } | null)?.unref?.();
  }
}

function tail(stream: NodeJS.ReadableStream | null): () => string {
  let value = "";
  stream?.on("data", (chunk: Buffer) => { value = (value + chunk.toString("utf8")).slice(-8_192); });
  return () => value.trim();
}

function spawnError(): Error {
  return new AgentStartupError("Could not start the bundled collector. Check permissions or reinstall the platform-specific extension.");
}

function failureHint(stderr: string): string {
  // Never surface raw stderr: it can include paths, private settings or arguments.
  if (stderr.includes("CODEX_HOME changed") || stderr.includes("collector settings are busy")) {
    return "Collector settings changed or are busy. Check CODEX_HOME and reopen the dashboard.";
  }
  if (stderr.includes("Cannot verify the Codex Usage upgrade")) {
    return "Cannot verify the Codex Usage upgrade. Check free disk space and keep the ledger and recovery snapshot. Do not downgrade or reset.";
  }
  if (/no sessions or archived_sessions|invalid Codex home|home does not exist/i.test(stderr)) {
    return "Choose a CODEX_HOME containing sessions or archived_sessions in Set Up Collector.";
  }
  if (/service|launchagent|scheduled task/i.test(stderr)) {
    return "Check the legacy service registration before retrying handoff.";
  }
  if (/settings|permission|access is denied/i.test(stderr)) {
    return "Check the selected CODEX_HOME and permissions on the private collector settings.";
  }
  return "Check free disk space and permissions for the ledger backup. Keep the ledger and backups intact; do not downgrade or reset.";
}
