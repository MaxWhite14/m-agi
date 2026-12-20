---
name: pptx
description: "Creates and updates PowerPoint (.pptx) decks from masters and layouts, embeds aspect-ratio-safe charts and images, formats compact slide tables, and verifies every slide visually using python-pptx and LibreOffice. Use for PowerPoint presentations; not for HTML/web slides (frontend-design) or Word docs (docx)."
---

# PowerPoint PPTX decks and slide verification
Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).
Follow `.agent-workflow/profiles/office-docs.md`.

## Procedure
1. Structure slides around masters and readability:
   - Reuse existing slide masters, layouts, theme colors, and placeholders instead of drawing ad-hoc unaligned boxes from scratch.
   - Enforce one clear takeaway per slide, concise scannable bullets, legible body font sizes (`>=14pt`), and generous outer margins.
2. Embed visuals, tables, and fonts safely:
   - Preserve exact aspect ratios on every embedded chart or image (never stretch width and height independently).
   - Keep slide tables compact (`<=6` columns, short cell values) and verify UTF-8/Cyrillic-capable fonts (`DejaVu`, `Noto`, `Liberation`) across titles, body text, and chart labels.
3. Protect source decks: never overwrite original template or user `.pptx` files in place; write the generated deck to a new output path.
4. Verify every rendered slide visually: convert via LibreOffice (`soffice --headless --convert-to pdf` followed by `pdftoppm -png`) and inspect each slide PNG for text overflow, overlapping shapes, clipped tables, or missing glyphs; mark visual check `Not run` explicitly if unavailable in the host.
