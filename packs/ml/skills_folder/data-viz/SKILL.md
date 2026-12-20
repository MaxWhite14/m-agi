---
name: data-viz
description: "Creates and verifies analytical and scientific charts, plots, and distributions using Matplotlib, Seaborn, Plotly, Altair, and ECharts with mandatory visual inspection of rendered PNG/SVG/HTML outputs. Use for quantitative data visualization; not for web UI, landing pages, or slide decks (frontend-design)."
---

# Analytical data visualization
Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).
Follow `.agent-workflow/profiles/ml-data.md`.

## Procedure
1. Pass the numbers-first gate before rendering: compute and inspect summary stats (`N`, null count, `min`/`p50`/`p95`/`max`, group totals) on the exact dataframe/series passed to the plotting library so broken joins or aggregations never hide behind visuals.
2. Enforce honest visual encoding and readability:
   - Match chart type to semantics (bars for discrete totals, lines for continuous ordered series, ECDFs/violins/box+strip for distributions); start bar and area value axes at zero.
   - Label axes with explicit units, timeframe/timezone and sample size (`N=`); replace crowded overlays (>5-6 series) with facets/small multiples.
   - Use a colorblind-safe palette (e.g. Okabe-Ito, Viridis) and verify UTF-8/Cyrillic font rendering for non-ASCII labels.
3. Run the mandatory rendered-artifact check:
   - Render headlessly (`Agg` backend, static PNG/SVG or self-contained HTML export) and verify non-zero file size.
   - Visually inspect every rendered PNG/SVG/HTML artifact (via image reader or headless screenshot) and fix clipped legends, overlapping tick labels, garbled glyphs or empty axes before finishing; if visual inspection is impossible in the host, mark it `Not run` explicitly.
4. Keep the reproducible plotting script alongside exact data/query provenance (source table, filters, snapshot timestamp).
