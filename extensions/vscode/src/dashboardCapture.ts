import type * as vscode from "vscode";
import type { AgentClient } from "./agentClient";
import type { CollectorContext, ObservedStatus } from "./collectorContext";
import type { AgentStatus } from "./types";

interface CaptureContext {
  collector: CollectorContext;
  acquire(): Promise<AgentClient | undefined>;
  matchesBinding(collector: string, ledger?: string): boolean;
  status(client?: AgentClient): Promise<AgentStatus | undefined>;
  capturing(): void;
  display(client: AgentClient, status?: AgentStatus): Promise<void>;
  displayDeferred(update: ObservedStatus): Promise<void>;
}

export async function captureUsage(context: CaptureContext, host: Pick<typeof vscode, "window" | "ProgressLocation">): Promise<void> {
  const generation = context.collector.generation;
  if (!context.collector.ready) return;
  const client = await context.acquire();
  if (!client || !context.collector.matches(generation)) return;
  const collector = client.dashboardIdentity();
  const ledger = client.takeHealthStatus()?.report_scope?.ledger_instance;
  const stillCurrent = () => context.collector.matches(generation) && client.dashboardIdentity() === collector
    && context.matchesBinding(collector, ledger);
  const release = context.collector.holdCapture(collector);
  context.capturing();
  try {
    const result = await host.window.withProgress(
      { location: host.ProgressLocation.Notification, title: "Capturing Codex usage changes" },
      () => client.post<{ outcome: string; elapsed_seconds: number }>("/v1/capture"),
    );
    if (!stillCurrent()) return;
    if (result.outcome !== "success") throw new Error("The collector reported a failed capture.");
    const status = await context.status(client);
    if (!stillCurrent()) return;
    if (!ledger || !status?.report_scope || ledger === status.report_scope.ledger_instance) {
      void host.window.showInformationMessage(`Codex usage captured in ${result.elapsed_seconds.toFixed(1)} seconds.`);
    }
    await context.display(client, status);
  } catch {
    if (!stillCurrent()) return;
    void host.window.showErrorMessage("Codex Usage capture failed. Recent activity may be missing.");
    await context.status();
  } finally {
    const deferred = release();
    if (deferred && stillCurrent()) await context.displayDeferred(deferred);
  }
}
