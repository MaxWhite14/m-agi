---
name: excel
description: "Builds, audits, and formats Excel (.xlsx, .xlsm, .csv) workbooks with live Excel formulas, recalculation verification, and clean number/column formatting using openpyxl, xlsxwriter, or LibreOffice. Use for spreadsheet models and tabular exports; not for big-data warehouse queries (big-data-analytics) or standalone charts (data-viz)."
---

# Excel workbooks and formula auditing
Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).
Follow `.agent-workflow/profiles/office-docs.md`.

## Procedure
1. Audit source workbooks safely before modifying:
   - Inspect hidden sheets/rows/columns, merged cell ranges, date epoch (`1900` vs `1904`), and text-formatted IDs/SKUs (preserve leading zeros as explicit strings).
   - Never open a formula workbook with `openpyxl(..., data_only=True)` and save back over it (saving strips all formulas); write outputs to a new path.
2. Drive calculations with live Excel formulas:
   - Prefer dynamic formulas (`SUM`, `SUMIFS`, `XLOOKUP`/`INDEX-MATCH`, `IFERROR`) over hardcoded Python-computed totals when building or updating models.
   - Keep assumptions in dedicated input cells with clear references rather than magic constants buried inside formulas.
3. Recalculate and verify zero formula errors:
   - Recalculate via LibreOffice headless (`soffice --headless --convert-to pdf` / `xlsx`) or a formula evaluator and assert zero `#REF!`, `#DIV/0!`, `#VALUE!`, `#NAME?`, or `#N/A` cells across all sheets.
4. Apply readable formatting: set explicit number/currency/date/percent formats, freeze header panes, enable filter headers where helpful, and auto-fit column widths with padding (plus wrap-text row heights) to prevent `###` truncation.
