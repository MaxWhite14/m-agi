---
name: frontend-design
description: "Builds or refines a user interface (web or app screens, landing pages, dashboards) or a visual artifact such as a diagram or slide deck within the project's design tokens. Use when the deliverable is visual; not for backend or API work."
compatibility: "Requires a browser or screenshot tool for visual verification."
---

# frontend-design

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Read `.agent-workflow/profiles/frontend.md`. Apply only the parts relevant to the requested surface.
2. Load design context: use the project's `DESIGN.md` if present; otherwise derive tokens (colors, type, spacing, radii, components) from existing code. For new work without either, offer to create one from `.agent-workflow/templates/DESIGN.md`.
3. Pick the surface mode (persuade, operate, read, experience) from the requested surface, not the product. For diagrams or slides, follow the matching profile section.
4. Build within the tokens and reuse existing components. Add a token or component deliberately instead of hardcoding values; skip the profile's refuse list.
5. Verify in a real browser when a browser tool is available: screenshots at widths 1440, 1024, 768 and 390; expected DOM state; no console errors or failed network/API requests; no horizontal overflow or clipped text. Without a browser tool, mark visual checks Not run and say so.
6. Check the accessibility floor from the profile: contrast, focus states, touch targets, reduced motion, keyboard reach.
7. Report drift between the code and `DESIGN.md` (missing, changed or unused tokens) instead of silently fixing either side.
Swarm: scouts locate existing components, tokens and page patterns; builders take independent screens or components; a checker reviews the integrated result against the profile checklist and screenshots.
