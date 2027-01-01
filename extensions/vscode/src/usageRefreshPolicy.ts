import type { AgentStatus, RenderedReport } from "./types";

type UsageStatus = RenderedReport["status"] & Pick<AgentStatus, "report_scope">;

export function captureFailed(status: Pick<AgentStatus, "last_capture_outcome">): boolean {
  return status.last_capture_outcome === "failed" || status.last_capture_outcome === "interrupted";
}

export function usageStatusFingerprint(status: UsageStatus): string {
  const { coverage } = status;
  const { plan_allowance: quota, image_backfill: images, speed } = status;
  const now = Date.now() / 1000;
  return JSON.stringify([
    status.ledger_revision,
    captureFailed(status),
    speed && [speed.revision, speed.metric_version, speed.complete, speed.pending, speed.unmeasurable,
      Object.entries(speed.reasons ?? {}).sort(([a], [b]) => a.localeCompare(b))],
    images && [images.status, images.complete, images.artifacts_total, images.tasks_total,
      images.tasks_completed, images.tasks_unavailable, images.pending_tasks],
    status.report_scope ?? null,
    coverage.complete,
    coverage.fraction,
    coverage.stale_sources,
    coverage.source_state ?? null,
    coverage.history_gap_sources ?? 0,
    coverage.pending_files,
    coverage.pending_bytes,
    quota?.probe_status ?? null,
    quota?.plan,
    quota?.active_buckets.map(b => [b.limit_id, b.slot, b.plan, b.duration_minutes,
      b.used_percent, b.reset_credits, b.timestamp, b.resets_at, b.resets_at !== null && b.resets_at <= now]),
    quota?.recovery && [quota.recovery.total, quota.recovery.complete, quota.recovery.pending, quota.recovery.unavailable],
  ]);
}

export function usageReportNeedsRefresh(
  renderedFingerprint: string | undefined,
  status: UsageStatus,
): boolean {
  return renderedFingerprint !== undefined
    && renderedFingerprint !== usageStatusFingerprint(status);
}
