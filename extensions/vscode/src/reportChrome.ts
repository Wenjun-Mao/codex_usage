import { calendarDay, reportZone } from "./reportCalendar";
import type { ControlState } from "./reportHtml";
import { icon } from "./reportIcons";

export function escapeHtml(value: string): string {
  return value.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;").replaceAll("'", "&#39;");
}

function rangeLabel({ range, reportScope }: ControlState): string {
  if (!reportScope?.timezone || !Number.isFinite(reportScope.day_start) ||
      (range !== "Today" && range !== "Yesterday")) return range;
  // The last instant before the report day is yesterday, even across DST.
  const instant = reportScope.day_start * 1000 - (range === "Yesterday" ? 1 : 0);
  try {
    return new Intl.DateTimeFormat("en-US", {
      timeZone: reportScope.timezone, month: "short", day: "numeric", year: "numeric",
    }).format(instant);
  } catch {
    return range;
  }
}

function selection(state: ControlState): string {
  const title = `Range: ${escapeHtml(state.range)}`;
  const date = escapeHtml(rangeLabel(state));
  const name = date === escapeHtml(state.range) ? title : `${title}, ${date}`;
  const calendar = state.view === "usage"
    ? `<a class="cu-select" href="command:codexUsage.selectRange" title="${title}" aria-label="${name}">${icon("calendar-days")}<span>${date}</span>${icon("chevron-down")}</a>`
    : '<h1>Task Storage</h1>';
  if (!state.projectCount) return calendar;
  // A fixed selection excludes newly discovered projects, even when the
  // user had checked every available item. Keep an explicit route back.
  const scope = `${state.projectCount} ${state.projectCount === 1 ? "project" : "projects"} selected. Change selection or show all projects`;
  return calendar + `<a class="cu-select cu-filter" href="command:codexUsage.selectProjects" title="${scope}" aria-label="${scope}">${icon("folder-closed")}Filtered${icon("chevron-down")}</a>`;
}

function freshness(state: ControlState): string {
  const source = state.view === "storage" ? "storage inventory" : state.cacheHit ? "render cache" : "ledger";
  const date = new Date(state.lastCaptureAt);
  const valid = Number.isFinite(date.getTime());
  const timeZone = reportZone(state.reportScope?.timezone);
  const stamp = valid ? date.toLocaleString(undefined, { timeZone }) : state.lastCaptureAt;
  const failed = state.lastCaptureFailed;
  const full = failed ? "Last attempt" : stamp ? "Last captured" : "Not captured yet";
  const detail = `${full} ${stamp} · Loaded in ${state.loadedSeconds.toFixed(2)}s · ${source} · v${state.version}`;
  const sameDay = valid && calendarDay(date, timeZone) === calendarDay(new Date(), timeZone);
  const time = valid ? date.toLocaleString(undefined, {
    timeZone,
    ...(!sameDay ? { month: "short", day: "numeric", year: "numeric" } : {}),
    hour: "numeric", minute: "2-digit",
  }) : stamp;
  const label = failed || !stamp ? full : "Captured";
  const mark = stamp && !failed ? '<i aria-hidden="true"></i>' : "";
  return `<span class="cu-freshness" title="${escapeHtml(detail)}">${mark}${label}${time ? " " + escapeHtml(time) : ""}</span>`;
}

export function companionControls(state: ControlState): string {
  const usage = state.view === "usage";
  const current = ' aria-current="page"';
  const theme = "Theme: " + state.theme.charAt(0).toUpperCase() + state.theme.slice(1);
  const symbol = state.theme === "auto" ? "monitor" : state.theme === "day" ? "sun" : "moon";
  return `<nav class="companion-actions" aria-label="Codex Usage controls" data-project-count="${state.projectCount}">
    <span class="cu-name">${icon("chart-no-axes-column-increasing")}Codex Usage</span>
    <span class="view-switch">
      <a href="command:codexUsage.showUsageView"${usage ? current : ""}>Usage</a>
      <a href="command:codexUsage.showStorageView"${usage ? "" : current}>Storage</a>
    </span>
    <span class="cu-global">
      <a class="primary" title="Read changed Codex task files into the usage ledger" href="command:codexUsage.captureNow">${icon("refresh-cw")}Capture Usage</a>
      <a class="cu-tool" href="command:codexUsage.selectTheme" title="${theme}">${icon(symbol)}<span class="cu-sr">${theme}</span></a>
    </span>
  </nav>`;
}

export function reportViewHeader(state: ControlState, status = freshness(state)): string {
  const heading = state.view === "usage" ? '<h1 class="cu-sr">Token Usage</h1>' : "";
  const reload = state.view === "storage"
    ? `<a class="cu-tool" href="command:codexUsage.refreshDashboard" title="Reload storage inventory" aria-label="Reload storage inventory">${icon("refresh-cw")}</a>` : "";
  return `<header class="report-header">${heading}${selection(state)}${reload}<span class="cu-status">${status}</span></header>`;
}
