// Restyle the collector's continuous report without rebuilding the charts,
// replacing their issued actions or changing the model-to-color mapping.
export const sectionStyles = `
  .report-shell .section, .report-section { padding-top:22px }
  .report-shell .section h2, .report-section h2 { font-size:17px; font-weight:650 }
  .report-shell .section h3 { font-size:14px; font-weight:600 }
  .report-shell .cu-heading { margin-bottom:0 }
  .report-shell .cu-heading h2 { margin:0 }
  .report-shell .table-scroll { border:0 }
  .report-shell table { background:none; font-variant-numeric:tabular-nums }
  .report-shell table :is(th,td) { padding-block:10px; border-bottom:1px solid var(--border-soft,var(--border)) }
  .report-shell table th { font-size:12px; background:none; color:var(--muted); font-weight:500 }
  .report-shell table thead th { border-color:var(--border) }
  .report-shell table :is(th,td):first-child { padding-left:0 }
  .report-shell table :is(th,td):last-child { padding-right:0 }
  .report-shell tbody tr:hover { background:var(--surface) }
  .report-shell .project-economics-models tr th:first-child { background:var(--bg) }
  .report-shell .report-section a { color:var(--cu-link) }
  .report-section h2 { margin:0 0 15px }
  .report-section small { font-size:11px }
  .report-section td:first-child { overflow-wrap:anywhere; min-width:140px }
  .report-section td:not(:first-child) { min-width:84px }

  .report-shell :is(.project-economics-heading,.image-activity-heading) {
    flex-direction:row; align-items:center; flex-wrap:wrap; gap:4px 12px; padding:0;
  }
  .report-shell :is(.project-economics-source,.image-activity-source) {
    border:none; padding:0; font-size:12px; font-weight:400;
  }
  .report-shell .project-economics-benchmark {
    background:none; border:0; padding:2px 0 6px;
  }
  .project-economics-benchmark-heading { flex-wrap:wrap; align-items:baseline }
  .project-economics-benchmark-heading strong { font-weight:500; color:var(--muted) }
  .project-economics-benchmark-heading > span { font-size:12px }
  .report-shell .project-economics-metrics { gap:16px; margin:16px 0 2px }
  .project-economics .project-economics-metrics dt { font-size:12px; font-weight:500 }
  .project-economics .project-economics-metrics dd { font-size:17px; margin-block:3px }
  .report-shell .project-economics-projects { gap:0 }
  .report-shell :is(.project-economics-project,.image-activity-project) {
    background:none; padding:0; border:0; border-top:1px solid var(--border-soft); border-radius:0;
  }
  .report-shell :is(.project-economics-project,.image-activity-project) > summary {
    position:relative; padding:12px 23px 12px 0; align-items:center; min-height:44px;
    font-weight:600; font-size:14px; overflow-wrap:anywhere; cursor:pointer; list-style:none;
  }
  .report-shell :is(.project-economics-project,.image-activity-project) > summary::-webkit-details-marker {
    display:none;
  }
  .report-shell :is(.project-economics-project,.image-activity-project) > summary::after {
    content:""; position:absolute; right:6px; top:calc(50% - 4px); width:6px; height:6px;
    border:solid var(--muted); border-width:1.5px 1.5px 0 0; transform:rotate(45deg);
  }
  .report-shell :is(.project-economics-project,.image-activity-project)[open] > summary::after {
    transform:rotate(135deg); border-color:var(--cu-link);
  }
  .report-shell :is(.project-economics-project,.image-activity-project) > summary:hover { color:var(--cu-link) }
  .report-shell :is(.project-economics-project-summary,.image-activity-project-summary) { font-weight:450; font-size:13px }
  .project-economics-project[open] .project-economics-project-body { padding-bottom:16px }
  .project-economics-project .project-economics-metrics { margin:0 0 14px }
  .report-shell .image-activity-metrics { gap:16px }
  .report-shell .image-activity-metrics > div { border:0; padding:0; background:none }
  .report-shell .image-activity-metrics dt { font-size:12px; font-weight:500 }
  .report-shell .image-activity-metrics dd { font-size:17px }
  .report-shell .image-activity-projects { gap:0 }
  .report-shell .image-activity > p { margin:0 }
  .report-shell :is(.token-accounting,.project-economics-secondary) > summary {
    font-size:13px; color:var(--cu-link); font-weight:500;
  }
  .report-shell .dashboard-grid { gap:26px; margin-block:24px }
  .report-shell .agent-activity { margin-bottom:24px }

  .report-shell :is(.ub-segment,.speed-modes,.comparison-scale-options,.cost-granularity-options) {
    padding:3px; gap:2px; border:0; border-radius:6px; background:var(--surface-soft);
  }
  .report-shell :is(.ub-segment,.speed-modes) a,
  .report-shell :is(.comparison-scale-options,.cost-granularity-options) label {
    border:0; padding:5px 9px; border-radius:4px; color:var(--muted);
    font-size:12px; line-height:1.45; font-weight:550; text-decoration:none;
  }
  .report-shell :is(.ub-segment,.speed-modes) a:is(:hover,[aria-current]),
  .report-shell :is(.comparison-scale-options,.cost-granularity-options) label:hover {
    color:var(--text);
  }
  .report-shell :is(.ub-segment,.speed-modes) a[aria-current=true],
  .report-shell #compare-scale-tokens:checked ~ .comparison-scale-toolbar label[for="compare-scale-tokens"],
  .report-shell #compare-scale-cost:checked ~ .comparison-scale-toolbar label[for="compare-scale-cost"],
  .report-shell #cost-trend-week:checked ~ .cost-granularity-toolbar label[for="cost-trend-week"],
  .report-shell #cost-trend-month:checked ~ .cost-granularity-toolbar label[for="cost-trend-month"] {
    background:var(--surface); color:var(--text); font-weight:650;
  }
  .report-shell :is(.ub-window,.speed-window) a { color:var(--cu-link); text-underline-offset:3px }
  @media(forced-colors:active) {
    .report-shell :is(.ub-segment,.speed-modes) a[aria-current=true],
    .report-shell #compare-scale-tokens:checked ~ .comparison-scale-toolbar label[for="compare-scale-tokens"],
    .report-shell #compare-scale-cost:checked ~ .comparison-scale-toolbar label[for="compare-scale-cost"],
    .report-shell #cost-trend-week:checked ~ .cost-granularity-toolbar label[for="cost-trend-week"],
    .report-shell #cost-trend-month:checked ~ .cost-granularity-toolbar label[for="cost-trend-month"] {
      text-decoration:underline;
    }
  }
  @media(max-width:720px) {
    .report-shell :is(.project-economics-project,.image-activity-project) > summary { align-items:flex-start }
    .report-shell .project-economics-benchmark-heading { gap:4px 12px }
    .report-shell :is(.project-economics-project-summary,.image-activity-project-summary) { font-size:12px }
  }
`;
