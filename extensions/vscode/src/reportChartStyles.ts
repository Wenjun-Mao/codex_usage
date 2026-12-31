import { plotStyles } from "./reportPlotStyles";

// One set of series colors applies to bars, legends, comparisons and speed.
// Keep the collector's color slot identities and its high contrast overrides.
const palette = `
  .report-shell {
    --cu-track:var(--surface-muted);
    --cu-rule:color-mix(in srgb,var(--border) 74%,transparent);
    --cu-grid:color-mix(in srgb,var(--muted) 23%,transparent);
    --cu-caption:color-mix(in srgb,var(--muted) 84%,var(--text));
    --cu-tip:light-dark(#fff,#1d242b);
  }
  @media(forced-colors:none) {
    body:not(.vscode-high-contrast,.vscode-high-contrast-light) .report-shell {
      --model-0:light-dark(#087386,#69c9e0); --model-1:light-dark(#915600,#ffc170);
      --model-2:light-dark(#297144,#8bce8f); --model-3:light-dark(#7941a1,#d894eb);
      --model-4:light-dark(#336abe,#80b9fb); --model-5:light-dark(#ac3967,#f28eae);
      --model-6:light-dark(#b94436,#f58870); --model-7:light-dark(#5b6a79,#a3acba);
      --model-8:light-dark(#965b1f,#edb16f); --model-9:light-dark(#7a7324,#cecf73);
      --model-10:light-dark(#6954af,#aa9be1); --model-11:light-dark(#087c6c,#6dccba);
      --heat-0:var(--surface-soft); --heat-1:light-dark(#d4e6e6,#213d41);
      --heat-2:light-dark(#a5d6d1,#295b5c); --heat-3:light-dark(#6db9b2,#35807a);
      --heat-4:light-dark(#38958c,#49aa98); --heat-5:light-dark(#087366,#80dfc6);
    }
  }
  .report-shell :is(.ub-axis,.ub-time-axis,.speed-y-axis,.speed-x-axis,.daily-bar-label,.heatmap-hour,.heatmap-day) {
    color:var(--muted); font-size:11.5px; font-variant-numeric:tabular-nums;
  }
  .report-shell :is(.chart-tooltip,.heatmap-tooltip,.speed-tooltip,.ub-hover-tooltip) {
    background:var(--cu-tip); color:var(--text); border:1px solid var(--border);
    border-radius:7px; box-shadow:0 4px 16px #0002; padding:9px 12px; line-height:1.45;
    font-size:12px; font-variant-numeric:tabular-nums; text-align:left; font-weight:400;
    overflow-wrap:anywhere; pointer-events:none;
  }
  .report-shell :is(.chart-tooltip-main,.heatmap-tooltip-main,.ub-hover-time) { font-weight:600 }
  .report-shell :is(.chart-tooltip-detail,.heatmap-tooltip-detail) { color:var(--cu-caption); opacity:1 }
`;

// Each calendar row starts with a day, followed by exactly 24 local hours.
// Keep the full tooltip inside the grid at both edges, even in a side pane.
const heatColumns = Array.from({ length: 24 }, (_, hour) =>
  `.heatmap-cell:nth-child(25n+${hour + 2}) { --cu-hour:${hour} }`).join("\n");

const heatmap = `
  .cu-heat-heading {
    display:flex; align-items:center; justify-content:space-between; flex-wrap:wrap;
    gap:8px 16px; margin-bottom:16px;
  }
  .cu-heat-heading h2 { margin:0 }
  .cu-heat-key { display:inline-flex; gap:3px; align-items:center; color:var(--muted); font-size:11px }
  .cu-heat-key i { width:13px; height:10px; border-radius:2px }
  .cu-heat-key i:first-child { margin-left:5px }
  .cu-heat-key i:last-child { margin-right:5px }
  .report-shell .heatmap-chart-scroll:has(> .heatmap-grid) { overflow:visible; padding:0; margin:0 }
  .report-shell .chart-scroll > p.empty-chart {
    margin:0; padding:20px 0; color:var(--muted); font-size:13px; overflow-wrap:anywhere;
  }
  .report-shell .heatmap-grid {
    --cu-day:44px; --cu-gap:4px; container-type:inline-size;
    width:100%; min-width:0; margin:0; gap:var(--cu-gap);
    grid-template-columns:var(--cu-day) repeat(24,minmax(0,1fr));
  }
  .report-shell :is(.heatmap-corner,.heatmap-day) { width:auto; text-align:left; padding:0 }
  .report-shell .heatmap-hour { padding-bottom:2px }
  .report-shell .heatmap-cell {
    width:100%; height:24px; border:0; border-radius:4px;
  }
  .report-shell .heatmap-cell:is(:hover,:focus-visible) {
    outline:2px solid var(--text); outline-offset:1px; box-shadow:none;
  }
  ${heatColumns}
  .report-shell .heatmap-cell .heatmap-tooltip {
    --cu-start:calc(var(--cu-day) + var(--cu-gap) + var(--cu-hour) * (100cqi - var(--cu-day)) / 24);
    --cu-width:min(238px,100cqi);
    left:clamp(calc(0px - var(--cu-start)),calc(50% - var(--cu-width)/2),calc(100cqi - var(--cu-width) - var(--cu-start)));
    width:var(--cu-width); max-width:none; transform:none;
  }
  @media(max-width:860px) {
    .report-shell .heatmap-grid { --cu-gap:3px }
    .report-shell .heatmap-cell { border-radius:3px; height:21px }
  }
  @media(max-width:560px) {
    .report-shell .heatmap-grid { --cu-day:36px; --cu-gap:2px }
    .report-shell .heatmap-cell { border-radius:2px; height:20px }
    .report-shell :is(.heatmap-hour,.heatmap-day) { font-size:10px }
  }
`;

const cost = `
  .report-shell .daily-bar-chart { --cu-height:182px; min-width:0 }
  .report-shell .daily-bars {
    position:relative; min-height:0; padding:0; gap:0; border-top:1px dashed var(--cu-grid);
  }
  .report-shell .daily-bars::before, .report-shell .daily-bars::after {
    content:""; position:absolute; left:0; right:0; top:calc(var(--cu-height) / 2);
    border-top:1px dashed var(--cu-grid); pointer-events:none;
  }
  .report-shell .daily-bars::after { top:var(--cu-height); border-top:1px solid var(--border) }
  .report-shell .daily-bar-slot { grid-template-rows:var(--cu-height) 23px }
  .report-shell .daily-bar-hit {
    height:var(--cu-height); container-type:inline-size; border:0; font-variant-numeric:tabular-nums;
  }
  .report-shell .daily-bar-fill {
    width:min(56%,44px); margin-inline:auto; background:var(--cu-link); border-radius:4px 4px 0 0;
  }
  .report-shell .daily-bar-hit:is(:hover,:focus-visible) .daily-bar-fill { background:var(--cu-root) }
  .report-shell .daily-bar-hit:focus-visible { outline:2px solid var(--cu-link); outline-offset:-2px }
  .report-shell .chart-max-label { margin-inline:0; margin-bottom:24px; text-align:right; font-size:12px }
  @container(min-width:76px) {
    #compare-scale-tokens:checked ~ * .daily-bar-fill[data-cost]::after { content:attr(data-tokens) }
    .daily-bar-fill[data-cost]::after {
      content:attr(data-cost); position:absolute; bottom:calc(100% + 5px); left:50%;
      transform:translateX(-50%); color:var(--cu-caption); font-size:11px;
      font-weight:550; max-width:calc(100cqi - 3px); overflow:hidden; text-overflow:ellipsis;
      white-space:nowrap;
    }
  }
  .report-shell .daily-bar-chart:has(.daily-bar-slot:only-child .daily-bar-fill[data-cost]) .chart-max-label {
    position:absolute; width:1px; height:1px; overflow:hidden; clip-path:inset(50%);
  }
  .report-shell .daily-bar-chart:has(.daily-bar-slot:only-child .daily-bar-fill[data-cost]) { padding-top:24px }
  .report-shell .daily-bar-chart:has(.daily-bar-slot:only-child) { --cu-height:105px }
  .report-shell .daily-bar-hit .chart-tooltip { bottom:calc(100% + 20px) }
  .report-shell .daily-bar-slot[style] .daily-bar-hit .chart-tooltip {
    --cu-tip-width:min(248px,calc(100vw - 60px));
    width:var(--cu-tip-width); right:auto;
    left:clamp(calc(0% - var(--bar-index) * 100%),calc(50% - var(--cu-tip-width) / 2),
      calc((var(--bar-count) - var(--bar-index)) * 100% - var(--cu-tip-width)));
    transform:none;
  }
  .report-shell .daily-bar-slot[style] .daily-bar-hit:is(:hover,:focus-visible) .chart-tooltip { transform:none }
  .report-shell .tooltip-chart-scroll { --chart-tooltip-top-reserve:106px }
`;

const comparison = `
  .report-shell :is(.project-column-heading,.role-column-heading,.project-total-heading) {
    font-size:12px; font-weight:500;
  }
  .report-shell .project-column-heading, .report-shell .breakdown-bar-label { text-align:left }
  .report-shell .breakdown-bar-label { font-size:13px; font-weight:600 }
  .report-shell :is(.project-role-track,.model-mix-track) {
    height:11px; border-radius:3px; background:var(--cu-track);
  }
  .report-shell :is(.model-segment,.model-mix-fill)::before {
    content:""; position:absolute; inset:-6px 0;
  }
  .report-shell :is(.project-breakdown-row,.model-mix-row):is(:hover,:focus-within) {
    background:color-mix(in srgb,var(--surface-soft) 60%,transparent);
  }
  .report-shell .project-role-group, .report-shell .model-swatch { border:0 }
  @media(forced-colors:none) {
    body:not(.vscode-high-contrast,.vscode-high-contrast-light) .model-mix-fill:not(:focus-visible) {
      box-shadow:none;
    }
    body:not(.vscode-high-contrast,.vscode-high-contrast-light) .model-segment + .model-segment:not(:focus-visible) {
      box-shadow:inset 1px 0 color-mix(in srgb,var(--bg) 38%,transparent);
    }
  }
  .report-shell :is(.model-mix-chart,.project-breakdown-chart) { min-width:0; max-width:none }
  .report-shell .project-role-metric { margin-bottom:4px; gap:6px }
  .report-shell .breakdown-bar-value {
    white-space:normal; text-align:right; line-height:1.6; overflow-wrap:anywhere;
  }
  .report-shell .breakdown-bar-value > span:not(.comparison-divider) { display:inline-block; max-width:100% }
  .report-shell .comparison-divider,
  .report-shell .project-role-metric > [aria-hidden=true] {
    display:inline-block; vertical-align:middle; width:3px; height:3px;
    font-size:0; background:var(--muted); opacity:.7; border-radius:50%;
  }
  .report-shell .comparison-divider { margin:0 6px }
  .report-shell .project-role-metric-total { font-weight:400; color:var(--muted) }
  #compare-scale-tokens:checked ~ .comparison-charts :is(.comparison-tokens,.project-role-metric-total),
  #compare-scale-cost:checked ~ .comparison-charts :is(.comparison-cost,.project-role-metric-cost) {
    color:var(--text); font-weight:620;
  }
  .report-shell .model-legend { margin-block:14px 4px; gap:8px 16px }
  .report-shell .model-swatch { width:9px; height:9px; border-radius:2px }
  .report-shell .model-legend-item { color:var(--cu-caption) }
  @media(min-width:721px) {
    .report-shell .project-breakdown-chart {
      grid-template-columns:17% repeat(2,minmax(154px,1fr)) fit-content(28%);
      column-gap:clamp(12px,2%,24px);
    }
    .report-shell .model-mix-chart {
      grid-template-columns:17% minmax(0,1fr) fit-content(34%); column-gap:clamp(12px,2%,24px);
    }
    .report-shell .project-role-metric > [aria-hidden=true]:nth-child(4) { display:none }
    .report-shell .project-role-share { margin-left:auto }
    .report-shell .project-total-heading { text-align:right }
    @supports(grid-template-columns:subgrid) {
      .report-shell :is(.project-breakdown-chart,.model-mix-chart) { row-gap:0 }
      .report-shell :is(.project-breakdown-header,.project-breakdown-row,.model-mix-row) {
        grid-column:1/-1; display:grid; grid-template-columns:subgrid; align-items:center;
        padding-block:10px; border-bottom:1px solid var(--cu-rule);
      }
      .report-shell .project-breakdown-header { padding-block:0 8px; border-color:var(--border) }
    }
  }
  @media(min-width:960px) {
    .report-shell .project-role-metric { font-size:12px }
    .report-shell .breakdown-bar-value { font-size:13px }
  }
  @media(max-width:900px) {
    /* Small segments may sit at either edge. Anchor their tooltip to
       the track, but keep each segment's own pointer and focus target. */
    .report-shell .project-role-track { position:relative }
    .report-shell :is(.project-role-group,.model-segment) { position:static; filter:none }
    .report-shell .model-segment::before {
      position:relative; display:block; height:calc(100% + 12px); top:-6px;
    }
    .report-shell .project-role-cell .model-segment .chart-tooltip,
    .report-shell .project-role-cell .model-segment:is(:hover,:focus-visible) .chart-tooltip {
      left:50%; right:auto; transform:translateX(-50%);
    }
  }
  @media(max-width:720px) {
    .report-shell .model-mix-chart { display:block }
    .report-shell .model-mix-row {
      display:grid; grid-template-columns:minmax(0,1fr) minmax(0,auto);
      align-items:center; gap:8px 12px; padding-block:12px; border-bottom:1px solid var(--cu-rule);
    }
    .report-shell .model-mix-track { grid-area:2/1/3/-1 }
    .report-shell .model-mix-row .breakdown-bar-value { max-width:52vw }
    .report-shell .model-mix-row .breakdown-bar-label { white-space:normal; overflow-wrap:anywhere }
    .report-shell .project-role-metric { margin:0; gap:5px }
    .report-shell .project-breakdown-row { gap:10px; padding-block:14px }
  }
`;

export const chartStyles = [palette, heatmap, cost, comparison, plotStyles].join("\n");
