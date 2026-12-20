---
name: pdf
description: "Extracts text, tables, and form data from PDFs (with OCR fallback for scans), merges/splits or fills forms, and generates publication-grade PDFs using pdfplumber, pymupdf, pypdf, ocrmypdf, reportlab, or weasyprint with visual raster inspection. Use for PDF tasks; not for Word (.docx) or PowerPoint (.pptx) decks."
---

# PDF processing and generation
Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).
Follow `.agent-workflow/profiles/office-docs.md`.

## Procedure
1. Triage source PDFs before parsing: check extracted character count and glyph validity per page; route empty, image-only, or garbled scans to OCR (`ocrmypdf` / Tesseract with explicit language packs such as `eng+rus`) instead of trusting empty text dumps.
2. Extract structured content with layout awareness:
   - Use coordinate-aware table/column parsers (`pdfplumber` or `pymupdf` blocks/tables) for multi-column pages and complex tables.
   - Reconcile extracted row counts, page counts, and financial/numeric totals against the source PDF.
3. Generate, merge, split, or fill PDFs safely:
   - Embed UTF-8/Cyrillic-capable fonts (`DejaVu`, `Noto`, `Liberation`) in `reportlab`/`weasyprint`, set explicit margins, headers/footers, and clean page breaks.
   - Never overwrite original user PDFs in place; write to a new output path and verify form field values (`NeedAppearances` or flattened appearances) persist.
4. Run mandatory visual verification: rasterize generated or filled pages (`pdftoppm -png` or `pymupdf` `get_pixmap`) and inspect every page for clipped tables, overlapping elements, missing glyphs, or blank pages; mark visual check `Not run` explicitly if unavailable in the host.
