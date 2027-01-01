import type { AgentStatus, RenderedReport, ReportPresentationScope } from "./types";
import { retainUsageReport, type ControlState } from "./reportHtml";
import { captureFailed } from "./usageRefreshPolicy";

type QuotaStatus = Pick<AgentStatus, "plan_allowance">;

interface UsageScope {
  key: string;
  dayEnd: number;
}

export function coversPresentationDay(presentation: ReportPresentationScope, now: number): boolean {
  return Number.isFinite(presentation.day_start) && Number.isFinite(presentation.day_end) &&
    now >= presentation.day_start * 1000 && now < presentation.day_end * 1000;
}

function scope(collector: string, query: string, presentation: ReportPresentationScope | undefined,
  status: QuotaStatus, now: number): UsageScope | undefined {
  const quota = status.plan_allowance;
  if (!presentation || !quota || typeof quota.last_probe_at !== "string" ||
      typeof presentation.ledger_instance !== "string" || !presentation.ledger_instance ||
      typeof presentation.timezone !== "string" || typeof presentation.auto_transitions !== "boolean" ||
      !coversPresentationDay(presentation, now)) return undefined;
  // A different probe can represent a different account. The collector has
  // no durable account identifier, so reuse only the same verified reading.
  const key = JSON.stringify([collector, query, presentation.timezone, presentation.day_start,
    presentation.day_end, presentation.auto_transitions, presentation.ledger_instance, quota.last_probe_at, quota.plan,
    quota.active_buckets]);
  return { key, dayEnd: presentation.day_end * 1000 };
}

/** Remember one complete presentation and match it only against proven scope. */
export class LastVerifiedUsage {
  private frame?: {
    scope?: UsageScope;
    collector: string;
    query: string;
    html: string;
    controls: ControlState;
    ledgerRevision: number;
    captureAt: number;
    complete: boolean;
    at: number;
  };

  clear(): void { this.frame = undefined; }

  matchesSelection(query: string): boolean { return this.frame?.query === query; }

  matchesCollector(collector: string): boolean {
    return this.frame !== undefined && this.frame.collector === collector;
  }

  conflictsWith(collector: string, query: string, status: AgentStatus, now = Date.now()): boolean {
    return this.frame?.scope !== undefined &&
      this.frame.scope.key !== scope(collector, query, status.report_scope, status, now)?.key;
  }

  accept(collector: string, query: string, report: RenderedReport, controls: ControlState, now = Date.now()): void {
    this.frame = { scope: scope(collector, query, report.report_scope, report.status, now),
      collector, query, html: report.html, controls, ledgerRevision: report.ledger_revision,
      complete: report.status.coverage?.complete === true,
      captureAt: Date.parse(report.status.last_capture_at), at: now };
  }

  retain(collector: string, query: string, status: AgentStatus, controls: ControlState, cspSource: string,
    error?: string, now = Date.now()): { html: string; dayEnd: number } | undefined {
    const requested = scope(collector, query, status.report_scope, status, now);
    const frame = this.frame;
    if (!requested || !frame || frame.scope?.key !== requested.key) return undefined;
    const captureAt = Date.parse(status.last_capture_at);
    // An authenticated health read can still predate the retained report.
    const currentFailure = captureFailed(status) && status.ledger_revision >= frame.ledgerRevision &&
      Number.isFinite(captureAt) && (Number.isNaN(frame.captureAt) || captureAt >= frame.captureAt);
    const retainedControls = { ...frame.controls, theme: controls.theme,
      ...(currentFailure ? { lastCaptureAt: status.last_capture_at, lastCaptureFailed: true } : {}) };
    return {
      html: retainUsageReport(frame.html, retainedControls, cspSource, frame.at, error,
        frame.complete && status.ledger_revision >= frame.ledgerRevision && status.coverage?.complete === false),
      dayEnd: requested.dayEnd,
    };
  }
}
