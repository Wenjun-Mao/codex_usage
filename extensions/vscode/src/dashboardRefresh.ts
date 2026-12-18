import type { Webview } from "vscode";
import type { AgentClient } from "./agentClient";
import type { DashboardNavigation } from "./dashboardNavigation";
import { coversPresentationDay, LastVerifiedUsage } from "./lastVerifiedUsage";
import { decorateUsageReport, renderError, renderLoading, renderStorageReport, type ControlState } from "./reportHtml";
import type { AgentStatus, ReportView, StorageSnapshot } from "./types";
import { captureFailed, usageReportNeedsRefresh, usageStatusFingerprint } from "./usageRefreshPolicy";

type Controls = Omit<ControlState, "view" | "cacheHit" | "loadedSeconds">;

export interface RefreshOptions {
  showErrors?: boolean;
  showLoading?: boolean;
  client?: AgentClient;
  status?: AgentStatus;
}

interface RefreshContext {
  webview: Webview;
  view: ReportView;
  controls(): Controls;
  reportQuery(): URLSearchParams;
  storageQuery(): URLSearchParams;
  acquire(interactive: boolean): Promise<AgentClient | undefined>;
  log(message: string): void;
}

/** Manage the one script-free view and order its requests and issued actions. */
export class DashboardRefresh {
  private readonly verified = new LastVerifiedUsage();
  private fingerprint?: string;
  private displayedRevision?: number;
  private binding?: { collector: string; ledger?: string };
  private serial = 0;
  private pending = false;
  private timer?: NodeJS.Timeout;

  constructor(private readonly navigation: DashboardNavigation) {}

  close(): void {
    ++this.serial;
    this.pending = false;
    clearTimeout(this.timer);
    this.binding = undefined;
    this.clearEvidence();
  }

  private clearEvidence(): void {
    this.verified.clear();
    this.fingerprint = undefined;
    this.displayedRevision = undefined;
    this.navigation.resetCollector();
  }

  matchesCollector(collector: string, ledger?: string): boolean {
    return !this.bindingChanged(collector, ledger);
  }

  collectorChanged(client: AgentClient, status: AgentStatus): boolean {
    return this.bindingChanged(client.dashboardIdentity(), status.report_scope?.ledger_instance);
  }

  private bindingChanged(collector: string, ledger?: string): boolean {
    return this.binding !== undefined && (this.binding.collector !== collector ||
      (this.binding.ledger !== undefined && ledger !== undefined && this.binding.ledger !== ledger));
  }

  private bind(collector: string, ledger?: string): boolean {
    const changed = this.bindingChanged(collector, ledger);
    if (changed) this.clearEvidence();
    this.binding = { collector, ledger: ledger ?? (changed ? undefined : this.binding?.ledger) };
    return changed;
  }

  needsAutomaticRefresh(client: AgentClient, status: AgentStatus): boolean {
    return this.collectorChanged(client, status) ||
      (!this.pending && status.ledger_revision >= (this.displayedRevision ?? -1) &&
        usageReportNeedsRefresh(this.fingerprint, status));
  }

  async run(context: RefreshContext, options: RefreshOptions): Promise<void> {
    const request = ++this.serial;
    clearTimeout(this.timer);
    const current = () => request === this.serial;
    const { webview, view } = context;
    const showLoading = options.showLoading ?? true;
    const showErrors = options.showErrors ?? showLoading;
    const controls = context.controls();
    const pendingControls = { ...controls, view, cacheHit: false, loadedSeconds: 0 };
    const loading = () => renderLoading(view === "usage" ? "Loading usage from the local ledger" :
      "Checking Task Storage metadata", webview.cspSource, controls.theme);
    let selection = "";
    let status: AgentStatus | undefined;
    let collector: string | undefined;
    let client: AgentClient | undefined;
    let feedbackVisible = false;
    this.pending = true;
    this.navigation.suspend();

    const feedback = (error?: string) => {
      if (!current()) return;
      clearTimeout(this.timer);
      feedbackVisible = true;
      const observed = client?.dashboardIdentity();
      if (collector && observed && observed !== collector) this.clearEvidence();
      const retained = view === "usage" && status && collector && observed === collector &&
        this.verified.retain(collector, selection, status, pendingControls, webview.cspSource, error);
      webview.html = retained ? retained.html : error ?
        renderError(error, webview.cspSource, controls.theme, true) : loading();
      if (retained) this.timer = setTimeout(() => {
        if (current()) webview.html = error ? renderError(error, webview.cspSource, controls.theme, true) : loading();
      }, Math.max(0, retained.dayEnd - Date.now()));
    };

    try {
      const query = view === "usage" ? context.reportQuery() : context.storageQuery();
      selection = query.toString();
      if (!(view === "usage" && this.verified.matchesSelection(selection))) {
        this.verified.clear();
        this.fingerprint = undefined;
        if (showLoading || view === "usage") webview.html = loading();
      } else {
        // Let a warm response update the Webview once. A slow refresh shows
        // its status, with old evidence only after authenticated scope proof.
        this.timer = setTimeout(() => { if (current()) feedback(); }, 200);
      }
      client = options.client ?? await context.acquire(showErrors);
      if (!current()) return;
      if (!client) {
        feedback("The local collector is unavailable.");
        return;
      }
      collector = client.dashboardIdentity();
      if (this.bind(collector, options.status?.report_scope?.ledger_instance)) feedback();
      const started = performance.now();
      if (view === "usage") {
        status = options.status ?? client.takeHealthStatus() ?? await client.get<AgentStatus>("/v1/status");
        if (!current()) return;
        if (collector !== client.dashboardIdentity()) {
          throw new Error("The collector changed during refresh.");
        }
        if (this.bind(collector, status.report_scope?.ledger_instance)) feedback();
        if (!this.verified.matchesCollector(collector) || this.verified.conflictsWith(collector, selection, status)) {
          this.verified.clear();
          if (!feedbackVisible && this.fingerprint !== undefined) feedback();
        }
        if (!compatible(status)) {
          this.verified.clear();
          feedback("Update the Codex Usage collector before loading this report. Reinstall the matching VSIX package.");
          return;
        }
        if (feedbackVisible) feedback();
        query.set("theme", "auto");
        this.navigation.query(query, selection, status);
        let report = await this.navigation.report(client, query, current);
        if (!current()) return;
        if (collector !== client.dashboardIdentity()) throw new Error("The collector changed during refresh.");
        if (status.report_scope && report.report_scope && !coversPresentationDay(report.report_scope, Date.now())) {
          this.verified.clear();
          feedback();
          const resetQuery = new URLSearchParams(selection);
          resetQuery.set("theme", "auto");
          this.navigation.reset();
          this.navigation.query(resetQuery, selection, status);
          report = await this.navigation.report(client, resetQuery, current);
          if (!current()) return;
          if (report.report_scope && !coversPresentationDay(report.report_scope, Date.now())) {
            throw new Error("The report date changed during refresh.");
          }
        }
        if (!current()) return;
        if (collector !== client.dashboardIdentity()) {
          throw new Error("The collector changed during refresh.");
        }
        if (this.bind(collector, report.report_scope?.ledger_instance)) {
          // The snapshot opened after a ledger swap. Discard a response that
          // could have carried an issued selection from the previous ledger.
          feedback();
          const freshQuery = new URLSearchParams(selection);
          freshQuery.set("theme", "auto");
          this.navigation.query(freshQuery, selection, status);
          report = await this.navigation.report(client, freshQuery, current);
          if (!current()) return;
          if (collector !== client.dashboardIdentity() ||
              this.bindingChanged(collector, report.report_scope?.ledger_instance)) {
            throw new Error("The collector changed during refresh.");
          }
        }
        clearTimeout(this.timer);
        const state = { ...pendingControls, loadedSeconds: report.elapsed_seconds,
          cacheHit: report.cache_hit, lastCaptureAt: report.status.last_capture_at,
          reportScope: report.report_scope,
          lastCaptureFailed: captureFailed(report.status) };
        const rendered = decorateUsageReport(report.html, state, webview.cspSource);
        this.verified.accept(collector, selection, report, state);
        this.displayedRevision = report.ledger_revision;
        this.fingerprint = usageStatusFingerprint({ ...report.status, report_scope: report.report_scope });
        this.navigation.accept(report);
        webview.html = rendered;
      } else {
        const snapshot = await client.get<StorageSnapshot>(`/v1/storage/snapshot${query.size ? `?${query}` : ""}`);
        if (collector !== client.dashboardIdentity()) throw new Error("The collector changed during refresh.");
        if (current()) webview.html = renderStorageReport(snapshot, {
          ...pendingControls, loadedSeconds: (performance.now() - started) / 1000,
        }, webview.cspSource);
      }
    } catch (error) {
      if (!current()) return;
      const message = error instanceof Error ? error.message : String(error);
      if (view === "usage" || showErrors) feedback(message);
      if (!showErrors) context.log(`[dashboard] Automatic refresh failed: ${message}`);
    } finally {
      if (current()) this.pending = false;
    }
  }
}

function compatible(status: AgentStatus): boolean {
  return status.speed?.metric_version === 1 && [
    "image-generation-accounting", "observed-output-speed-v1",
    "usage-allowance-breakdown-v1", "on-demand-allowance-history-v1",
  ].every(capability => status.capabilities?.includes(capability));
}
