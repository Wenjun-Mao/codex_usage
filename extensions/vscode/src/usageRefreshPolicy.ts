import type { AgentStatus, RenderedReport } from "./types";

type UsageStatus = RenderedReport["status"] & Pick<AgentStatus, "report_scope">;

export function captureFailed(status: Pick<AgentStatus, "last_capture_outcome">): boolean {
  return status.last_capture_outcome === "failed" || status.last_capture_outcome === "interrupted";
}

export function usageStatusFingerprint(status: UsageStatus): string {
  const { coverage } = status;
  const quota = status.plan_allowance;
  return JSON.stringify([
    status.ledger_revision,
    captureFailed(status),
    status.speed?.revision ?? null,
    status.speed?.metric_version ?? null,
    status.report_scope ?? null,
    coverage.complete,
    coverage.fraction,
    coverage.stale_sources,
    coverage.source_state ?? null,
    coverage.history_gap_sources ?? 0,
    coverage.pending_files,
    coverage.pending_bytes,
    quota?.probe_status ?? null,
    quota?.active_buckets.map(bucket => [bucket.limit_id, bucket.duration_minutes,
      bucket.resets_at !== null && bucket.resets_at <= Date.now() / 1000]) ?? null,
  ]);
}

export function usageReportNeedsRefresh(
  renderedFingerprint: string | undefined,
  status: UsageStatus,
): boolean {
  return renderedFingerprint !== undefined
    && renderedFingerprint !== usageStatusFingerprint(status);
}
