import * as fs from "fs/promises";
import * as http from "http";
import * as os from "os";
import * as path from "path";
import { createHash } from "crypto";
import type { AgentStatus } from "./types";

const API_VERSION = 1;
const ACCOUNTING_CAPABILITY = "physical-lineage-accounting-v2";
const MAX_REQUEST_BYTES = 2 * 1024 * 1024;
const MAX_RESPONSE_BYTES = 64 * 1024 * 1024;

interface AgentDescriptor {
  pid: number;
  api_version: number;
  port: number;
  token: string;
  codex_home: string;
  process_owner?: "background" | "transient";
  parent_pid?: number;
  launch_id?: string | null;
}

interface AgentSettingsFile {
  codex_home?: unknown;
}

export class AgentUnavailableError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "AgentUnavailableError";
  }
}

export class AgentIncompatibleError extends Error {
  constructor() {
    super("The running collector lacks compatible accounting support. Update or stop it from its owning client, then reopen the dashboard.");
    this.name = "AgentIncompatibleError";
  }
}

export class AgentRequestError extends Error {
  constructor(message: string, readonly status: number, readonly code?: string) {
    super(message);
    this.name = "AgentRequestError";
  }
}

export class AgentClient {
  private healthStatus?: AgentStatus;
  private replacementIdentity?: string;
  private constructor(
    private descriptor: AgentDescriptor,
    private readonly descriptorPath: string,
  ) {}

  static async discover(environment: NodeJS.ProcessEnv = process.env): Promise<AgentClient> {
    const codexHome = await resolveCodexHome(environment);
    return this.discoverAt(codexHome);
  }

  static async discoverAt(codexHome: string): Promise<AgentClient> {
    const descriptorPath = path.join(codexHome, ".codex-usage", "agent.json");
    const descriptor = await readDescriptor(descriptorPath, codexHome);
    const client = new AgentClient(descriptor, descriptorPath);
    await client.verifyHealth();
    return client;
  }

  get<T>(requestPath: string): Promise<T> {
    return this.requestReadWithRetry<T>(requestPath);
  }

  post<T>(requestPath: string, body: Record<string, unknown> = {}): Promise<T> {
    if (this.replacementIdentity !== undefined) {
      return Promise.reject(new AgentUnavailableError("Collector identity changed before the write."));
    }
    return this.request<T>("POST", requestPath, body);
  }

  get processId(): number {
    return this.descriptor.pid;
  }

  dashboardIdentity(): string {
    return this.replacementIdentity ?? dashboardIdentity(this.descriptor);
  }

  takeHealthStatus(): AgentStatus | undefined {
    const status = this.healthStatus;
    this.healthStatus = undefined;
    return status;
  }

  get processOwner(): "background" | "transient" | undefined {
    return this.descriptor.process_owner;
  }

  isSameAgent(other: AgentClient): boolean {
    return this.descriptor.pid === other.descriptor.pid
      && this.descriptor.token === other.descriptor.token
      && samePath(this.descriptor.codex_home, other.descriptor.codex_home);
  }

  isTransientOwnedBy(parentPid: number, launchId: string | undefined): boolean {
    return launchId !== undefined
      && this.descriptor.process_owner === "transient"
      && this.descriptor.parent_pid === parentPid
      && this.descriptor.launch_id === launchId;
  }

  private async requestReadWithRetry<T>(requestPath: string): Promise<T> {
    if (this.replacementIdentity !== undefined) {
      await this.refreshDescriptor();
      return this.request<T>("GET", requestPath);
    }
    try {
      return await this.request<T>("GET", requestPath);
    } catch (error) {
      if (!(error instanceof AgentUnavailableError)) throw error;
      await this.refreshDescriptor();
      return this.request<T>("GET", requestPath);
    }
  }

  private async refreshDescriptor(): Promise<void> {
    const descriptor = await readDescriptor(this.descriptorPath, this.descriptor.codex_home);
    this.replacementIdentity = dashboardIdentity(descriptor);
    this.healthStatus = undefined;
    const replacement = new AgentClient(descriptor, this.descriptorPath);
    await replacement.verifyHealth();
    this.descriptor = descriptor;
    this.replacementIdentity = undefined;
    this.healthStatus = replacement.healthStatus;
  }

  private async verifyHealth(): Promise<void> {
    const health = await this.request<unknown>("GET", "/v1/health", undefined, 2_000);
    if (!isRecord(health) || health.ok !== true) {
      throw new AgentUnavailableError("Collector API is unavailable.");
    }
    if (health.api_version !== API_VERSION || !Array.isArray(health.capabilities)
      || !health.capabilities.every(value => typeof value === "string")
      || !health.capabilities.includes(ACCOUNTING_CAPABILITY)) {
      // Incompatibility is not unavailability: the supervisor must not launch
      // another writer or change settings when an older collector is healthy.
      throw new AgentIncompatibleError();
    }
    if (isRecord(health.status) && isRecord(health.status.coverage)
        && Number.isSafeInteger(health.status.ledger_revision)) {
      this.healthStatus = health.status as unknown as AgentStatus;
    }
  }

  private request<T>(method: "GET" | "POST", requestPath: string, body?: Record<string, unknown>, timeoutMs?: number): Promise<T> {
    if (!requestPath.startsWith("/v1/") || requestPath.includes("://") || /[\r\n]/u.test(requestPath)) {
      return Promise.reject(new Error("Invalid collector request path."));
    }
    const encoded = body === undefined ? undefined : Buffer.from(JSON.stringify(body));
    if (encoded && encoded.length > MAX_REQUEST_BYTES) {
      return Promise.reject(new Error("Collector request body exceeds the companion limit."));
    }
    return new Promise((resolve, reject) => {
      const request = http.request({
        host: "127.0.0.1",
        port: this.descriptor.port,
        path: requestPath,
        method,
        headers: {
          Authorization: `Bearer ${this.descriptor.token}`,
          "Content-Type": "application/json",
          ...(encoded ? { "Content-Length": encoded.length } : {}),
        },
        // Active operations must not inherit the global agent's idle timeout.
        timeout: timeoutMs ?? 0,
      }, (response) => {
        const declaredLength = Number(response.headers["content-length"] ?? 0);
        if (Number.isFinite(declaredLength) && declaredLength > MAX_RESPONSE_BYTES) {
          request.destroy(new Error("Collector response exceeded the companion limit."));
          return;
        }
        const chunks: Buffer[] = [];
        let size = 0;
        response.on("data", (chunk: Buffer) => {
          size += chunk.length;
          if (size > MAX_RESPONSE_BYTES) {
            request.destroy(new Error("Collector response exceeded the companion limit."));
            return;
          }
          chunks.push(chunk);
        });
        response.on("end", () => {
          try {
            const payload = JSON.parse(Buffer.concat(chunks).toString("utf8")) as unknown;
            if ((response.statusCode ?? 500) >= 400) {
              const detail = isRecord(payload) && typeof payload.error === "string" ? payload.error : "Collector request failed.";
              const code = isRecord(payload) && typeof payload.code === "string" ? payload.code : undefined;
              reject(new AgentRequestError(detail, response.statusCode ?? 500, code));
            } else {
              resolve(payload as T);
            }
          } catch (error) {
            reject(new Error(`Collector returned invalid JSON: ${errorMessage(error)}`));
          }
        });
      });
      request.on("timeout", () => request.destroy(new Error("Collector health check timed out.")));
      request.on("error", (error) => reject(new AgentUnavailableError(error.message)));
      if (encoded) request.write(encoded);
      request.end();
    });
  }
}

function dashboardIdentity(descriptor: AgentDescriptor): string {
  const { pid, codex_home, port, token } = descriptor;
  return createHash("sha256").update(JSON.stringify([pid, codex_home, port, token])).digest("hex");
}

export async function resolveCodexHome(environment: NodeJS.ProcessEnv = process.env): Promise<string> {
  const settings = settingsFilePath(environment);
  try {
    const payload = JSON.parse(await fs.readFile(settings, "utf8")) as AgentSettingsFile;
    if (typeof payload.codex_home === "string" && payload.codex_home.trim()) {
      return path.resolve(expandHome(payload.codex_home.trim()));
    }
  } catch (error) {
    if (!isMissingFile(error)) throw error;
  }
  const configured = environment.CODEX_HOME?.trim();
  return path.resolve(expandHome(configured || path.join(os.homedir(), ".codex")));
}

export function settingsFilePath(environment: NodeJS.ProcessEnv = process.env): string {
  const override = environment.CODEX_USAGE_DATA_DIR?.trim();
  if (override) return path.join(expandHome(override), "settings.json");
  if (process.platform === "darwin") return path.join(os.homedir(), "Library", "Application Support", "Codex Usage", "settings.json");
  if (process.platform === "win32") return path.join(environment.LOCALAPPDATA || path.join(os.homedir(), "AppData", "Local"), "Codex Usage", "settings.json");
  return path.join(environment.XDG_CONFIG_HOME || path.join(os.homedir(), ".config"), "codex-usage", "settings.json");
}

export function samePath(
  left: string,
  right: string,
  platform: NodeJS.Platform = process.platform,
): boolean {
  const normalizedLeft = path.resolve(left);
  const normalizedRight = path.resolve(right);
  return platform === "win32"
    ? normalizedLeft.toLocaleLowerCase() === normalizedRight.toLocaleLowerCase()
    : normalizedLeft === normalizedRight;
}

function parseDescriptor(value: unknown): AgentDescriptor {
  if (!isRecord(value) || typeof value.pid !== "number" || !Number.isInteger(value.pid) || value.pid < 1 || typeof value.api_version !== "number" || !Number.isInteger(value.api_version) || value.api_version < 1 || typeof value.port !== "number" || !Number.isInteger(value.port) || value.port < 1 || value.port > 65535 || typeof value.token !== "string" || value.token.length < 32 || typeof value.codex_home !== "string") {
    throw new Error("descriptor has invalid connection details");
  }
  if (value.api_version !== API_VERSION) throw new AgentIncompatibleError();
  const processOwner = value.process_owner;
  const parentPid = value.parent_pid === null ? undefined : value.parent_pid;
  const launchId = value.launch_id;
  if (processOwner !== undefined && processOwner !== "background" && processOwner !== "transient") {
    throw new Error("descriptor has invalid process ownership details");
  }
  if (parentPid !== undefined && (typeof parentPid !== "number" || !Number.isInteger(parentPid) || parentPid < 1)) {
    throw new Error("descriptor has invalid process ownership details");
  }
  if (processOwner === "transient" && parentPid === undefined) {
    throw new Error("transient descriptor is missing its parent process");
  }
  if (processOwner !== "transient" && parentPid !== undefined) {
    throw new Error("only transient descriptors may have a parent process");
  }
  if (launchId !== undefined && launchId !== null
    && (processOwner !== "transient" || typeof launchId !== "string" || !/^[0-9a-f]{48}$/u.test(launchId))) {
    throw new Error("descriptor has invalid launch ownership details");
  }
  return {
    pid: value.pid,
    api_version: value.api_version,
    port: value.port,
    token: value.token,
    codex_home: value.codex_home,
    ...(processOwner === undefined ? {} : { process_owner: processOwner }),
    ...(parentPid === undefined ? {} : { parent_pid: parentPid }),
    ...(launchId === undefined ? {} : { launch_id: launchId }),
  };
}

async function readDescriptor(descriptorPath: string, codexHome: string): Promise<AgentDescriptor> {
  let descriptor: AgentDescriptor;
  try {
    descriptor = parseDescriptor(JSON.parse(await fs.readFile(descriptorPath, "utf8")));
  } catch (error) {
    if (error instanceof AgentIncompatibleError) throw error;
    throw new AgentUnavailableError(`Collector descriptor unavailable: ${errorMessage(error)}`);
  }
  if (!samePath(descriptor.codex_home, codexHome)) {
    throw new AgentUnavailableError("Collector descriptor belongs to a different Codex home.");
  }
  return descriptor;
}

function expandHome(value: string): string {
  if (value === "~") return os.homedir();
  return value.startsWith(`~${path.sep}`) ? path.join(os.homedir(), value.slice(2)) : value;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isMissingFile(error: unknown): boolean {
  return isRecord(error) && error.code === "ENOENT";
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}
