# Office documents profile

Apply these invariants whenever reading, generating, or editing PDF, Excel, Word, or PowerPoint documents.

- Never overwrite original user source documents in place without explicit confirmation;
  write generated or modified artifacts to a new output path or explicit destination.
- Embed and verify UTF-8/Cyrillic-capable fonts (e.g. DejaVu, Noto, Liberation) across
  all generated PDF, DOCX, and PPTX outputs so non-ASCII text never renders as missing glyphs.
- Maintain zero tolerance for Excel formula errors (`#REF!`, `#DIV/0!`, `#VALUE!`,
  `#NAME?`, `#N/A`) and stale cached formula values; recalculate before delivery.
- Visually inspect rendered pages or slides (`pdftoppm -png`, `pymupdf`, or LibreOffice
  headless `soffice --headless --convert-to pdf`) before declaring done; if the host
  cannot render or inspect images, mark the visual check `Not run` explicitly.
- Protect PII and confidential document contents: never paste sensitive financial, HR,
  medical, or contract text into logs, memory notes, or git diffs.
- Keep output structure reproducible: preserve document styles, number formats, and
  explicit dimensions instead of relying on viewer auto-guessing.
