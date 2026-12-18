import { AgentClient, AgentUnavailableError, samePath } from "./agentClient";
import { AgentStartup, AgentStartupError, type AgentStartupOptions } from "./agentStartup";
import { canonicalHome, resolveHomePath } from "./collectorPaths";

const STOP_MS = 15_000;
const HANDOFF_CAPTURE_MS = 5 * 60_000;

interface LedgerIdentity {
  codex_home: string;
  ledger_revision: number;
  agent_pid?: number;
}

interface CaptureOutcome {
  outcome: string;
  error?: string;
}

export interface AgentSupervisorOptions extends AgentStartupOptions {
  discover?: (codexHome: string) => Promise<AgentClient>;
}

export interface LegacyServiceStatus {
  supported: boolean;
  installed: boolean;
  recognized: boolean;
  detail: string;
}

/**
 * Owns only the transient collector it starts. The collector itself owns the
 * cross-process lock, so a stale descriptor can never make VS Code create a
 * second ledger writer.
 */
export class AgentSupervisor {
  private readonly discover: (codexHome: string) => Promise<AgentClient>;
  private readonly startup: AgentStartup;
  private managedHome: string | undefined;
  private managedClient: AgentClient | undefined;
  private managedLaunchId: string | undefined;
  private starting: Promise<AgentClient> | undefined;
  private startingHome: string | undefined;
  private failure?: { home: string; error: AgentStartupError };
  private changing = false;
  private deactivated = false;

  constructor(private readonly options: AgentSupervisorOptions) {
    this.discover = options.discover ?? AgentClient.discoverAt;
    this.startup = new AgentStartup(options);
  }

  async acquire(retryFailed = true): Promise<AgentClient> {
    const codexHome = await this.codexHome();
    if (this.changing) throw new Error("Wait for the current collector change to finish.");
    if (this.deactivated) throw new Error("The collector supervisor is closing.");
    if (this.starting) {
      if (this.startingHome === undefined || !samePath(this.startingHome, codexHome)) {
        throw new Error("The collector is still starting for another CODEX_HOME.");
      }
      return this.starting;
    }
    this.startingHome = codexHome;
    this.starting = this.connect(codexHome, retryFailed).finally(() => {
      this.starting = undefined;
      this.startingHome = undefined;
    });
    return this.starting;
  }

  private async connect(home: string, retryFailed = true): Promise<AgentClient> {
    let client: AgentClient;
    try {
      client = await this.discover(home);
    } catch (error) {
      if (!(error instanceof AgentUnavailableError) || this.deactivated) throw error;
      // Status polling can find a late descriptor but must not repeat a failed upgrade.
      if (!retryFailed && this.failure && samePath(this.failure.home, home)) throw this.failure.error;
      return this.start(home);
    }
    await this.checkHome(home);
    return this.remember(home, client);
  }

  private async start(home: string): Promise<AgentClient> {
    try {
      await this.checkHome(home);
      const client = this.remember(home, await this.startup.start(home, this.discover));
      await this.checkHome(home);
      return client;
    } catch (error) {
      if (error instanceof AgentStartupError) this.failure = { home, error };
      throw error;
    }
  }

  private remember(home: string, client: AgentClient): AgentClient {
    if (this.deactivated) throw new Error("The collector supervisor is closing.");
    if (this.failure && samePath(this.failure.home, home)) this.failure = undefined;
    const launchId = this.startup.launchId(home);
    if (launchId && this.managedLaunchId !== launchId && client.isTransientOwnedBy(this.startup.parentPid, launchId)) {
      this.managedHome = home;
      this.managedClient = client;
      this.managedLaunchId = launchId;
    }
    return client;
  }

  async configureCodexHome(codexHome: string, expectedHome?: string): Promise<AgentClient> {
    return this.change(() => this.configure(codexHome, expectedHome));
  }

  private async change<T>(operation: () => Promise<T>): Promise<T> {
    if (this.changing || this.deactivated) throw new Error("A collector change is already in progress or VS Code is closing.");
    this.changing = true;
    try {
      return await operation();
    } finally {
      this.changing = false;
    }
  }

  private async configure(codexHome: string, expectedHome?: string): Promise<AgentClient> {
    if (!codexHome.trim()) throw new Error("Choose a CODEX_HOME folder first.");
    const current = expectedHome === undefined ? await this.codexHome() : resolveHomePath(expectedHome);
    const target = await canonicalHome(codexHome.trim());
    if (this.starting && (this.startingHome === undefined || !samePath(this.startingHome, target))) {
      throw new Error("Wait for the current collector startup before changing CODEX_HOME.");
    }
    await this.checkHome(current);
    if (samePath(current, target)) return this.starting ?? this.connect(target);
    try {
      await this.discover(target);
    } catch (error) {
      if (!(error instanceof AgentUnavailableError)) throw error;
    }
    await this.checkHome(current);
    await this.stopOrRejectCurrentCollector(current);
    await this.checkHome(current);
    await this.startup.control(["--set-codex-home", target], current);
    await this.checkHome(target);
    return this.connect(target);
  }

  async currentCodexHome(): Promise<string> {
    return this.codexHome();
  }

  async legacyServiceStatus(): Promise<LegacyServiceStatus> {
    const output = await this.startup.control(["--service-status"]);
    let status: LegacyServiceStatus;
    try {
      status = JSON.parse(output) as LegacyServiceStatus;
    } catch {
      throw new Error("The bundled collector returned an invalid service status.");
    }
    if (typeof status?.installed !== "boolean" || typeof status.recognized !== "boolean"
      || typeof status.supported !== "boolean" || typeof status.detail !== "string") {
      throw new Error("The bundled collector returned an invalid service status.");
    }
    return status;
  }

  async handoffLegacyService(expectedHome?: string): Promise<{ ledgerRevision: number; codexHome: string }> {
    return this.change(() => this.handoff(expectedHome));
  }

  private async handoff(expectedHome?: string): Promise<{ ledgerRevision: number; codexHome: string }> {
    const home = expectedHome === undefined ? await this.codexHome() : resolveHomePath(expectedHome);
    await this.checkHome(home);
    if (this.starting) {
      if (!samePath(this.startingHome ?? "", home)) {
        throw new Error("The collector is still starting for another CODEX_HOME.");
      }
      await this.starting;
    }
    const registration = await this.legacyServiceStatus();
    if (!registration.supported || !registration.installed || !registration.recognized) {
      throw new Error("No recognized Codex Usage background service is registered. Nothing was changed.");
    }
    const previous = await this.handoffOwner(home);
    const alreadyOwned = previous !== undefined && this.isManagedClient(home, previous);
    if (previous && previous.processOwner !== "background" && !alreadyOwned) {
      throw new Error("The active collector belongs to another client. Close that client before handoff.");
    }
    const revision = previous ? (await this.ledgerIdentity(previous, home)).ledger_revision : 0;
    const confirmed = await this.handoffOwner(home);
    if (previous ? !confirmed || !previous.isSameAgent(confirmed) : confirmed !== undefined) {
      throw new Error("Collector ownership changed. The service was left untouched.");
    }
    await this.checkHome(home);
    await this.startup.control(["--uninstall-service"], home);
    const afterRemoval = await this.legacyServiceStatus();
    if (!afterRemoval.supported || afterRemoval.installed) {
      throw new Error("Service removal was not confirmed. Check the legacy service registration before retrying.");
    }
    if (previous && !alreadyOwned) await this.waitForAgentExit(home, previous);
    await this.checkHome(home);
    const client = alreadyOwned ? await this.discover(home) : await this.start(home);
    if ((alreadyOwned && !previous?.isSameAgent(client)) || !this.isManagedClient(home, client)) {
      throw new Error("A different collector acquired the ledger. Close it, then retry handoff.");
    }
    const beforeCapture = await this.ledgerIdentity(client, home);
    if (beforeCapture.ledger_revision < revision) {
      throw new Error("Ledger revision decreased during handoff. Stop and inspect the selected CODEX_HOME.");
    }
    await this.checkHome(home);
    let capture: CaptureOutcome;
    try {
      capture = await client.post<CaptureOutcome>("/v1/capture", {}, HANDOFF_CAPTURE_MS);
    } catch {
      throw new Error("The service was retired, but the first VS Code capture could not be confirmed. Check the dashboard before retrying.");
    }
    if (capture.outcome !== "success") {
      throw new Error(`The first VS Code capture failed: ${capture.error || capture.outcome || "unknown outcome"}.`);
    }
    const afterCapture = await this.ledgerIdentity(client, home);
    const current = await this.discover(home);
    if (!client.isSameAgent(current) || !this.isManagedClient(home, current)) {
      throw new Error("Collector ownership changed during the first capture. Check the dashboard before retrying.");
    }
    await this.checkHome(home);
    if (afterCapture.ledger_revision < beforeCapture.ledger_revision) {
      throw new Error("Ledger revision decreased after capture. Stop and inspect the selected CODEX_HOME.");
    }
    return { ledgerRevision: afterCapture.ledger_revision, codexHome: home };
  }

  private async handoffOwner(home: string): Promise<AgentClient | undefined> {
    try {
      return this.remember(home, await this.discover(home));
    } catch (error) {
      if (!(error instanceof AgentUnavailableError) || error.uncertainOwner) throw error;
      if (this.startup.runningHome) throw new Error("Wait for the bundled collector to finish starting before handoff.");
      return undefined;
    }
  }

  private async checkHome(home: string): Promise<void> {
    if (!samePath(home, await this.codexHome()) || this.deactivated) {
      throw new Error("Collector change interrupted. Check the selected CODEX_HOME and service registration.");
    }
  }

  private async ledgerIdentity(client: AgentClient, home: string): Promise<LedgerIdentity> {
    const status = await client.get<LedgerIdentity>("/v1/status", { retry: false, timeoutMs: STOP_MS });
    if (typeof status?.codex_home !== "string" || !samePath(status.codex_home, home)
      || (status.agent_pid !== undefined && status.agent_pid !== client.processId)
      || !Number.isSafeInteger(status.ledger_revision) || status.ledger_revision < 0) {
      throw new Error("The collector status does not match the selected CODEX_HOME and ledger.");
    }
    return status;
  }

  async stopManagedAgent(deactivate = false): Promise<boolean> {
    if (deactivate) {
      this.deactivated = true;
      this.startup.close();
    }
    const client = this.managedClient;
    const home = this.managedHome;
    this.managedClient = undefined;
    this.managedHome = undefined;
    const launchId = this.managedLaunchId;
    this.managedLaunchId = undefined;
    if (!client || !home) return false;
    try {
      const current = await this.discover(home);
      if (!client.isSameAgent(current) || !current.isTransientOwnedBy(this.startup.parentPid, launchId)) {
        return false;
      }
      try {
        await current.post("/v1/shutdown", {}, STOP_MS);
      } catch (error) {
        if (!(error instanceof AgentUnavailableError)) throw error;
      }
      await this.waitForAgentExit(home, current, true);
      return true;
    } catch (error) {
      if (!(error instanceof AgentUnavailableError)) throw error;
      if (this.startup.runningHome) await this.waitForAgentExit(home, client, true);
      return true;
    }
  }

  private async stopOrRejectCurrentCollector(codexHome: string): Promise<void> {
    let active: AgentClient;
    try {
      active = this.remember(codexHome, await this.discover(codexHome));
    } catch (error) {
      if (!(error instanceof AgentUnavailableError) || error.uncertainOwner) throw error;
      if (this.startup.runningHome) throw new Error("Wait for the current collector to finish before changing CODEX_HOME.");
      return;
    }
    if (!this.isManagedClient(codexHome, active)) {
      throw new Error(
        "Another client owns the active collector. Stop it from its owning client before changing CODEX_HOME.",
      );
    }
    await this.checkHome(codexHome);
    if (!await this.stopManagedAgent()) {
      throw new Error("The collector ownership changed before CODEX_HOME could be updated.");
    }
  }

  private isManagedClient(codexHome: string, client: AgentClient): boolean {
    return this.managedHome !== undefined
      && this.managedClient !== undefined
      && samePath(this.managedHome, codexHome)
      && this.managedClient.isSameAgent(client)
      && client.isTransientOwnedBy(this.startup.parentPid, this.managedLaunchId);
  }

  private async waitForAgentExit(home: string, previous: AgentClient, owned = false): Promise<void> {
    const deadline = performance.now() + STOP_MS;
    for (let waited = 0; waited < STOP_MS && performance.now() < deadline; waited += 250) {
      try {
        const current = await this.discover(home);
        if (!previous.isSameAgent(current)) {
          throw new Error("Another collector acquired the ledger. Close it from its owning client before continuing.");
        }
      } catch (error) {
        if (!(error instanceof AgentUnavailableError)) throw error;
        // The listener closes before the native worker releases the writer lock.
        if (!owned || !this.startup.runningHome) return;
      }
      await this.startup.sleep(250);
    }
    throw new Error("The previous collector is still running. Let it finish closing, then reopen the dashboard.");
  }

  private async codexHome(): Promise<string> {
    const value = (await this.options.getCodexHome()).trim();
    if (!value) throw new Error("Choose a CODEX_HOME folder before starting Codex Usage.");
    return resolveHomePath(value);
  }
}
