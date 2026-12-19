// The collector supplies the axes, anchors and point geometries. Keep plot
// marks in their original coordinate system, including gaps in observations.
const axes = `
  .report-shell :is(.ub-window,.speed-window):has([aria-disabled=true]):not(:has(a)) {
    display:none;
  }
  .report-shell :is(.speed-grid,.ub-scroll > svg > line[stroke="var(--border)"]) {
    stroke:var(--cu-grid); stroke-dasharray:3 4; vector-effect:non-scaling-stroke;
  }
  .report-shell .speed-grid:first-of-type,
  .report-shell .ub-scroll > svg > line[stroke="var(--border)"][y1="180"] {
    stroke:var(--border); stroke-dasharray:none;
  }
  .report-shell :is(.speed-legend,.ub-legend) {
    color:var(--cu-caption); gap:8px 16px; font-size:12px;
  }
  .report-shell :is(.ub-legend i,.ub-hover-row i):not(.ub-account-swatch) {
    width:9px; height:9px; border-radius:2px;
  }
  .report-shell :is(.speed-window nav,.ub-window) { align-items:center; gap:8px 12px }
  .report-shell :is(.speed-window,.ub-window) a { border:0; padding:4px 0; text-decoration:none }
  .report-shell :is(.speed-window,.ub-window) a:hover { text-decoration:underline }
  .report-shell :is(.speed-window,.ub-window) [aria-disabled=true] { opacity:1; color:var(--muted) }
  .report-shell :is(.speed-progress,.ub-time-context) { font-size:11.5px }
  .report-shell :is(.usage-breakdown,.observed-speed) details:not(.ub-window-picker,.ub-details) > summary {
    color:var(--cu-caption); font-size:12.5px; font-weight:500; line-height:1.6;
  }
  .report-shell :is(.usage-breakdown,.observed-speed) details > summary:hover {
    color:var(--cu-link);
  }
`;

const usage = `
  .report-shell .ub-controls { margin:14px 0 }
  .report-shell .ub-window-picker > summary { color:var(--cu-link); cursor:pointer }
  .report-shell .ub-axis-linked { margin-block:18px 12px }
  .report-shell .ub-bar-key { border-radius:2px; overflow:hidden }
  .report-shell .ub-linked-axis-name strong { font-weight:600 }
  .report-shell .ub-legend span { display:inline-flex; align-items:center; min-width:0 }
  .report-shell .ub-legend i { flex-shrink:0; margin-right:6px }
  .report-shell .ub-chart { margin-top:12px }
  .report-shell .ub-account-point {
    r:1.7px; stroke:var(--bg); stroke-width:2px; paint-order:stroke fill;
  }
  .report-shell .ub-account-point[data-latest=true] { r:3.4px; stroke-width:3px }
  .report-shell .ub-account-point:hover { r:4px; stroke-width:3px }
  .report-shell .ub-hover-time { padding-bottom:6px; border-bottom:1px solid var(--border) }
  .report-shell .ub-hover-total { margin:6px 0; font-weight:600 }
  .report-shell .ub-hover-row { gap:4px 6px; align-items:baseline; color:var(--cu-caption) }
  .report-shell .ub-hover-row strong { color:var(--text); font-weight:550 }
  .report-shell .ub-rank {
    padding:10px 0; margin:0; border-bottom:1px solid var(--cu-rule); font-size:13px;
    font-variant-numeric:tabular-nums;
  }
  .report-shell .ub-rank:is(:hover,:focus-within) { background:var(--surface) }
  .report-shell .ub-rank a { color:var(--cu-link); font-weight:550; text-decoration:none }
  .report-shell .ub-rank a:hover { text-decoration:underline }
  .report-shell .ub-stack { height:11px; border-radius:3px; overflow:hidden; background:var(--cu-track) }
  .report-shell .ub-stack > * + * { box-shadow:inset 1px 0 var(--bg) }
  .report-shell .ub-rank strong { font-size:13px; font-weight:600 }
  @media(max-width:560px) {
    .report-shell .ub-chart.ub-shared { grid-template-columns:54px minmax(0,1fr) 54px }
    .report-shell .ub-account-point { r:2.5px }
    .report-shell .ub-account-point[data-latest=true] { r:4px }
    .report-shell .ub-hover-tooltip { padding:7px 8px }
  }
`;

const disclosures = `
  .report-shell .usage-breakdown:has(> .ub-details) { position:relative; margin-bottom:0 }
  .report-shell .project-economics-list { margin:0 0 16px }
  .report-shell .usage-breakdown > .ub-details { margin:10px 0 0 }
  .report-shell :is(.project-economics-list,.usage-breakdown > .ub-details,.ub-window-picker) > summary {
    display:flex; width:fit-content; align-items:center; gap:8px; padding:4px 0;
    font-size:13px; font-weight:550; cursor:pointer; list-style:none; color:var(--cu-link);
  }
  .report-shell :is(.project-economics-list,.ub-details,.ub-window-picker) > summary::-webkit-details-marker {
    display:none;
  }
  .report-shell :is(.project-economics-list,.ub-details,.ub-window-picker) > summary::after {
    content:""; display:block; width:6px; height:6px; margin:0 3px 3px 1px;
    border:solid currentColor; border-width:0 1.5px 1.5px 0; transform:rotate(45deg);
  }
  .report-shell :is(.project-economics-list,.ub-details,.ub-window-picker)[open] > summary::after {
    transform:rotate(225deg); margin-bottom:-3px;
  }
  .report-shell :is(.project-economics-list,.ub-details,.ub-window-picker) > summary:focus-visible {
    outline:2px solid var(--cu-link); outline-offset:2px;
  }
  .report-shell .project-economics-list[open] > summary { margin-bottom:10px }
  .report-shell .ub-details > .ub-note { font-variant-numeric:tabular-nums; line-height:1.55 }
  .report-shell .ub-window-picker > div {
    padding:4px; background:var(--cu-tip); border:1px solid var(--border);
    border-radius:6px; box-shadow:0 4px 16px #0002; width:max-content; margin-top:4px;
  }
  .report-shell .ub-window-picker a { padding:7px 10px; border-radius:4px }
  .report-shell .ub-window-picker a:hover { background:var(--cu-track) }
  @media(max-width:529px) {
    .usage-breakdown:has(> .ub-details) .ub-segment:first-child { order:-2 }
    .usage-breakdown:has(> .ub-details) .ub-window-picker {
      order:-1; margin-left:auto!important; position:relative;
    }
    .report-shell .ub-window-picker > div { position:absolute; right:0; z-index:9 }
  }
  @media(min-width:530px) {
    .usage-breakdown:has(> .ub-details) > h2:has(+ .ub-controls .ub-window-picker) { max-width:calc(100% - 160px) }
    .usage-breakdown:has(> .ub-details) .ub-window-picker {
      position:absolute; top:19px; right:0; z-index:9;
    }
    .report-shell .ub-window-picker > summary { margin-left:auto; color:var(--cu-caption) }
    .report-shell .ub-window-picker > div { margin-left:auto }
  }

  /* The selected metric and grain are already visible in the controls.
     Preserve the complete axis descriptions for assistive technology. */
  .usage-breakdown:has(> .ub-details) .ub-usage-heading > :is(.ub-linked-axis-name,.ub-note),
  .usage-breakdown:has(> .ub-details) .ub-account-title strong {
    position:absolute; clip-path:inset(50%); width:1px; height:1px; overflow:hidden; white-space:nowrap;
  }
  .usage-breakdown:has(> .ub-details) .ub-linked-head {
    display:flex; flex-wrap:wrap; align-items:center; justify-content:space-between; gap:10px 18px;
  }
  .usage-breakdown:has(> .ub-details) .ub-account-heading {
    display:flex; align-items:center; gap:7px; margin-left:auto;
  }
  .usage-breakdown:has(> .ub-details) :is(.ub-linked-head .ub-legend,.ub-account-title,.ub-dot-key) {
    margin:0;
  }
  .usage-breakdown:has(> .ub-details) .ub-meter-legend { color:var(--text); font-weight:550 }
  .usage-breakdown:has(> .ub-details) .ub-account-title:has(+ .ub-meter-legend .ub-account-swatch) i { display:none }
  .usage-breakdown:has(> .ub-details) .ub-chart { margin-top:17px }
`;

const speed = `
  .report-shell .speed-heading h2 { margin:0 }
  .report-shell .speed-legend { margin-block:12px 16px }
  .report-shell .speed-unit { font-size:11px; margin:0 }
  .report-shell .speed-trend { stroke-width:2.25; stroke-linecap:round }
  .report-shell .speed-marker { stroke:var(--bg) }
  .report-shell .speed-point-small .speed-marker { stroke:currentColor; fill:var(--bg) }
  .report-shell .speed-point:is(:hover,:focus) .speed-marker { stroke:var(--text); stroke-width:2.5 }
  .report-shell .speed-series-label {
    padding-left:9px; font-variant-numeric:tabular-nums;
  }
  .report-shell .speed-series-labels:not(.speed-series-list) .speed-series-label::before {
    content:""; position:absolute; top:3px; bottom:3px; left:0; width:2px;
    border-radius:2px; background:currentColor;
  }
  .report-shell .speed-series-label strong { font-weight:600 }
  .report-shell .speed-series-label small { color:var(--cu-caption) }
  .report-shell .speed-tooltip strong { border-bottom:1px solid var(--border); padding-bottom:5px; margin-bottom:6px }
  @container(min-width:800px) {
    .report-shell .speed-chart-grid { grid-template-columns:44px minmax(0,1fr) 146px; column-gap:10px }
    .report-shell .speed-series-labels:not(.speed-series-list) .speed-series-label {
      display:flex; flex-wrap:wrap; align-items:baseline; justify-content:space-between;
      gap:0 4px; padding-block:7px;
    }
    .report-shell .speed-series-labels:not(.speed-series-list) .speed-series-label::before {
      top:7px; bottom:7px;
    }
    .report-shell .speed-series-label small { font-size:12px }
  }
`;

export const plotStyles = [axes, usage, disclosures, speed].join("\n");
