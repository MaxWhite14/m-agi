---
name: docx
description: "Creates and edits Word (.docx) documents, fills templates across split XML runs, and configures styles, headers/footers, numbering, and tables using python-docx and OOXML with LibreOffice render verification. Use for Word documents; not for PDFs (pdf) or plain markdown docs (docs)."
---

# Word DOCX creation and editing
Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).
Follow `.agent-workflow/profiles/office-docs.md`.

## Procedure
1. Inspect document structure before editing: audit existing paragraph/character styles, headers, footers, section page setups, numbering lists, and tables via `python-docx` or raw OOXML (`word/document.xml`) so template structure stays intact.
2. Replace placeholders safely across split XML runs:
   - Never assume `{{key}}` sits inside a single `<w:r>` run; merge or map run text ranges across paragraph/table-cell/header/footer runs while preserving the anchor run's character formatting.
   - Re-check the saved XML for any leftover unreplaced `{{...}}` tokens.
3. Enforce clean typography and table layout:
   - Set UTF-8/Cyrillic-capable fonts (`DejaVu`, `Noto`, `Liberation`), explicit table column widths, cell padding, repeating header rows (`w:tblHeader`), and `cantSplit` on table rows.
   - Write to a new output path so original template or user `.docx` files remain untouched.
4. Verify rendered layout: convert via LibreOffice (`soffice --headless --convert-to pdf` followed by `pdftoppm -png`) and visually inspect pages for broken page breaks, orphaned headings, or overflowing tables; mark visual check `Not run` explicitly if unavailable in the host.
