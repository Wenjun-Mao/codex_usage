import { reportStamp } from "./reportCalendar";
import { companionControls, escapeHtml, reportViewHeader } from "./reportChrome";
import { reportDetails } from "./reportDetails";
import { companionStyle } from "./reportStyles";
import { collectUsageWarnings, warningsFooter } from "./reportWarnings";
import type { ReportPresentationScope, ReportTheme, ReportView, StorageSnapshot } from "./types";

export const WEBVIEW_COMMANDS = [
  "codexUsage.captureNow",
  "codexUsage.selectRange",
  "codexUsage.selectProjects",
  "codexUsage.selectTheme",
  "codexUsage.showUsageView",
  "codexUsage.showStorageView",
  "codexUsage.analyzeTaskStorage",
  "codexUsage.refreshDashboard",
  "codexUsage.navigateSpeed",
  "codexUsage.navigateBreakdown",
  "codexUsage.navigateAllowanceHistory",
] as const;

export interface ControlState {
  range: string;
  theme: ReportTheme;
  projectCount: number;
  loadedSeconds: number;
  cacheHit: boolean;
  version: string;
  view: ReportView;
  lastCaptureAt: string;
  lastCaptureFailed?: boolean;
  reportScope?: ReportPresentationScope;
}

export function decorateUsageReport(html: string, state: ControlState, cspSource: string,
  retained?: { verifiedAt: number; error?: string; nowPartial?: boolean }): string {
  // The issued breakdown and timing charts can be tens of MB. Pass them
  // through untouched unless the collector also put notices in that tail.
  const end = html.lastIndexOf("</main>");
  const charts = html.indexOf('<section class="section usage-breakdown"');
  const split = charts >= 0 && charts < end ? charts : end;
  const { content, issued, footer } = split < 0 ? { content: html, issued: "", footer: "" }
    : collectUsageWarnings(html.slice(0, split), state, retained?.error, html.slice(split, end));
  const status = retained
    ? `<span role="status" class="cu-retained">${retained.error ? "" : "Refreshing usage · "}Last verified ${escapeHtml(reportStamp(new Date(retained.verifiedAt), state.reportScope?.timezone))}</span>`
    : undefined;
  const caution = retained?.nowPartial
    ? '<p class="capture-coverage" role="status">Latest history is partial. Showing the previous report.</p>' : "";
  const chrome = companionControls(state) + reportViewHeader(state, status) + caution;
  const head = applyThemeAttribute(reportDetails(content), state.theme)
    .replace(/<head\b[^>]*>/i, head => head + companionCsp(cspSource))
    .replace(/<\/head>/i, end => companionStyle() + end)
    .replace(/<main\b[^>]*>/i, main => main + chrome);
  return split < 0 ? head : head + issued + footer + html.slice(end);
}

export function retainUsageReport(html: string, state: ControlState, cspSource: string,
  verifiedAt: number, error?: string, nowPartial = false): string {
  // These are the commands issued by the old evidence, before the extension
  // adds its current selection controls. No history or chart link survives.
  const readOnly = html.replace(/\s+href=(?:"command:[^"]*"|'command:[^']*')/giu, ' aria-disabled="true"');
  return decorateUsageReport(readOnly, state, cspSource, { verifiedAt, error, nowPartial });
}

export function renderStorageReport(snapshot: StorageSnapshot, state: ControlState, cspSource: string): string {
  const totals = snapshot.totals;
  const rows = snapshot.task_trees.map((tree) => {
    const flags = [
      tree.has_history_amplification ? "History amplification" : "",
      tree.has_media_amplification ? "Inline media" : "",
      tree.has_active_root_history_risk ? "Active root risk" : "",
      tree.has_missing_root ? "Root missing" : "",
    ].filter(Boolean).join(", ") || "None";
    const analyze = tree.analysis_status === "complete" ? "" : `<a class="icon-action" title="Analyze task storage" href="${commandUri("codexUsage.analyzeTaskStorage", [tree.root_task_id])}">Analyze</a>`;
    return `<tr><td><strong>${escapeHtml(tree.title || tree.root_task_id)}</strong><small>${escapeHtml(tree.root_task_id)}</small></td><td>${escapeHtml(tree.project_label || "Unassigned")}</td><td>${formatBytes(tree.total_bytes)}</td><td>${formatBytes(tree.root_bytes)}</td><td>${formatBytes(tree.descendant_bytes)}<small>${tree.descendant_count.toLocaleString()} descendants</small></td><td>${escapeHtml(flags)}</td><td>${analyze}</td></tr>`;
  }).join("");
  return `<!doctype html><html lang="en" data-codex-theme="${escapeHtml(state.theme)}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">${companionCsp(cspSource)}${baseStyle()}${companionStyle()}<title>Codex Task Storage</title></head><body><main class="report-shell">${companionControls(state)}${reportViewHeader(state)}<section class="metric-strip" aria-label="Task storage summary"><div><span>Total corpus</span><strong>${formatBytes(totals.total_bytes)}</strong></div><div><span>Root tasks</span><strong>${formatBytes(totals.root_bytes)}</strong></div><div><span>Descendants</span><strong>${formatBytes(totals.descendant_bytes)}</strong></div><div><span>Task trees</span><strong>${totals.task_tree_count.toLocaleString()}</strong></div><div><span>Files</span><strong>${totals.physical_file_count.toLocaleString()}</strong></div></section><section class="report-section"><h2>Largest Task Trees</h2><div class="table-scroll"><table><thead><tr><th>Task</th><th>Project</th><th>Total</th><th>Root</th><th>Descendants</th><th>Flags</th><th aria-label="Actions"></th></tr></thead><tbody>${rows}</tbody></table></div></section>${warningsFooter(state, snapshot.diagnostics.map(escapeHtml))}</main></body></html>`;
}

export function renderLoading(message: string, cspSource: string, theme: ReportTheme = "auto"): string {
  return `<!doctype html><html data-codex-theme="${escapeHtml(theme)}"><head>${companionCsp(cspSource)}${baseStyle()}</head><body><main class="loading"><span></span>${escapeHtml(message)}</main></body></html>`;
}

export function renderError(message: string, cspSource: string, theme: ReportTheme = "auto", retry = false): string {
  const action = retry ? '<p><a href="command:codexUsage.refreshDashboard">Retry loading view</a></p>' : '';
  return `<!doctype html><html data-codex-theme="${escapeHtml(theme)}"><head>${companionCsp(cspSource)}${baseStyle()}</head><body><main class="report-shell"><h1>Codex Usage</h1><div class="notice error">${escapeHtml(message)}</div>${action}</main></body></html>`;
}

function companionCsp(cspSource: string): string {
  const policy = `default-src 'none'; img-src data:; style-src 'unsafe-inline'; font-src ${cspSource}`;
  return `<meta http-equiv="Content-Security-Policy" content="${escapeHtml(policy)}">`;
}

function baseStyle(): string {
  return `<style>
    :root { color-scheme: light; --bg: #f5f7f9; --surface: #ffffff; --surface-soft: #edf1f4; --text: #172027; --muted: #64717b; --border: #d5dce1; --accent: #087ea4; --accent-strong: #05627f; --accent-soft: rgba(8,126,164,.10); --warning: #9b6900; --warning-soft: #fff4d2; --danger: #bb3748; --danger-soft: #fee9ec; --shadow-soft: 0 1px 2px rgba(23,32,39,.08); }
    html[data-codex-theme="night"] { color-scheme: dark; --bg: #101316; --surface: #15191d; --surface-soft: #1e242a; --text: #edf2f5; --muted: #9ba7b1; --border: #303840; --accent: #43b4da; --accent-strong: #75cbe7; --accent-soft: rgba(67,180,218,.16); --warning: #e0ab34; --warning-soft: #3b311c; --danger: #ff7485; --danger-soft: #3d2228; --shadow-soft: 0 1px 2px rgba(0,0,0,.22); }
    @media (prefers-color-scheme: dark) {
      html[data-codex-theme="auto"] { color-scheme: dark; --bg: #101316; --surface: #15191d; --surface-soft: #1e242a; --text: #edf2f5; --muted: #9ba7b1; --border: #303840; --accent: #43b4da; --accent-strong: #75cbe7; --accent-soft: rgba(67,180,218,.16); --warning: #e0ab34; --warning-soft: #3b311c; --danger: #ff7485; --danger-soft: #3d2228; --shadow-soft: 0 1px 2px rgba(0,0,0,.22); }
    }
    html[data-codex-theme="auto"] body.vscode-dark { color-scheme: dark; --bg: var(--vscode-editor-background, #101316); --surface: var(--vscode-sideBar-background, #15191d); --surface-soft: #1e242a; --text: var(--vscode-editor-foreground, #edf2f5); --muted: var(--vscode-descriptionForeground, #9ba7b1); --border: var(--vscode-panel-border, #303840); --accent: var(--vscode-textLink-foreground, #43b4da); --accent-strong: #75cbe7; --accent-soft: rgba(67,180,218,.16); --warning: #e0ab34; --warning-soft: #3b311c; --danger: #ff7485; --danger-soft: #3d2228; --shadow-soft: 0 1px 2px rgba(0,0,0,.22); }
    body.vscode-high-contrast { --bg: var(--vscode-editor-background, #000); --surface: var(--bg); --surface-soft: var(--bg); --text: var(--vscode-editor-foreground, #fff); --muted: var(--text); --border: var(--vscode-contrastBorder, #fff); --accent: var(--vscode-textLink-foreground, #0ff); --accent-strong: var(--vscode-textLink-activeForeground, #fff); --accent-soft: transparent; --warning-soft: transparent; --danger-soft: transparent; }
    * { box-sizing: border-box; }
    body { margin: 0; background: var(--bg); color: var(--text); font: 14px/1.4 system-ui, -apple-system, "Segoe UI", sans-serif; }
    .report-shell { max-width: 1180px; margin: 0 auto; padding: 24px; }
    h1 { font-size: 26px; letter-spacing: 0; }
    h2 { margin: 0 0 4px; font-size: 17px; letter-spacing: 0; }
    .section-help { margin: 0 0 12px; color: var(--muted); font-size: 12px; }
    .metric-strip { display: grid; grid-template-columns: repeat(5, minmax(0, 1fr)); margin: 20px 0 26px; border-block: 1px solid var(--border); }
    .metric-strip div { display: grid; min-width: 0; gap: 3px; padding: 13px 12px; border-right: 1px solid var(--border); }
    .metric-strip div:last-child { border-right: 0; }
    .metric-strip span, small { display: block; color: var(--muted); font-size: 10px; }
    .metric-strip strong { font-size: 20px; font-variant-numeric: tabular-nums; overflow-wrap: anywhere; }
    .report-section { padding-top: 18px; border-top: 1px solid var(--border); }
    .table-scroll { overflow: auto; border: 1px solid var(--border); }
    table { width: 100%; border-collapse: collapse; background: var(--surface); font-variant-numeric: tabular-nums; }
    th, td { padding: 9px 10px; border-bottom: 1px solid var(--border); text-align: right; vertical-align: middle; }
    th:first-child, td:first-child { text-align: left; }
    th { background: var(--surface-soft); color: var(--muted); font-size: 11px; }
    tbody tr:last-child td { border-bottom: 0; }
    td strong, td small { display: block; }
    .icon-action { color: var(--accent); }
    .notice { margin: 10px 0; padding: 10px 12px; border-left: 4px solid var(--warning); background: var(--warning-soft); }
    .notice.error { border-left-color: var(--danger); background: var(--danger-soft); }
    .loading { display: flex; justify-content: center; align-items: center; gap: 10px; min-height: 50vh; color: var(--muted); }
    .loading span { width: 14px; height: 14px; border: 2px solid var(--border); border-top-color: var(--accent); border-radius: 50%; animation: spin .8s linear infinite; }
    @keyframes spin { to { transform: rotate(360deg); } }
    @media (max-width: 760px) {
      .report-shell { padding: 16px; }
      .metric-strip { grid-template-columns: repeat(2, minmax(0, 1fr)); }
      .metric-strip div { border-bottom: 1px solid var(--border); }
      .metric-strip div:nth-child(2n) { border-right: 0; }
      .metric-strip div:last-child { grid-column: 1 / -1; border-bottom: 0; }
    }
    @media (max-width: 430px) {
      .metric-strip { grid-template-columns: minmax(0, 1fr); }
      .metric-strip div { border-right: 0; }
      .metric-strip div:last-child { grid-column: auto; }
    }
  </style>`;
}

function applyThemeAttribute(html: string, theme: ReportTheme): string {
  return /<html[^>]*data-codex-theme=/i.test(html)
    ? html.replace(/data-codex-theme="[^"]*"/i, `data-codex-theme="${escapeHtml(theme)}"`)
    : html.replace(/<html([^>]*)>/i, `<html$1 data-codex-theme="${escapeHtml(theme)}">`);
}

function commandUri(command: string, args: unknown[]): string {
  return `command:${command}?${encodeURIComponent(JSON.stringify(args))}`;
}

function formatBytes(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return "0 B";
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  const index = Math.min(Math.floor(Math.log(value) / Math.log(1024)), units.length - 1);
  return `${(value / 1024 ** index).toFixed(index === 0 ? 0 : 1)} ${units[index]}`;
}
