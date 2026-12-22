---
# Format: google-labs-code/design.md (Apache-2.0). Tokens here are normative.
# All values below are PLACEHOLDERS; replace them with the project's real values.
version: alpha
name: PLACEHOLDER Product Name
description: PLACEHOLDER one-line visual identity summary
colors:
  primary: "#1F2933"
  on-primary: "#FFFFFF"
  secondary: "#52606D"
  accent: "#2563EB"
  on-accent: "#FFFFFF"
  surface: "#FFFFFF"
  neutral: "#F5F7FA"
typography:
  h1:
    fontFamily: PLACEHOLDER Sans
    fontSize: 2.5rem
    fontWeight: 700
    lineHeight: 1.2
  body-md:
    fontFamily: PLACEHOLDER Sans
    fontSize: 1rem
    lineHeight: 1.5
  label-sm:
    fontFamily: PLACEHOLDER Sans
    fontSize: 0.875rem
    fontWeight: 600
rounded:
  sm: 4px
  md: 8px
spacing:
  sm: 8px
  md: 16px
  lg: 32px
components:
  button-primary:
    backgroundColor: "{colors.accent}"
    textColor: "{colors.on-accent}"
    typography: "{typography.label-sm}"
    rounded: "{rounded.sm}"
    padding: 12px
  card:
    backgroundColor: "{colors.surface}"
    rounded: "{rounded.md}"
    padding: 16px
---

## Overview
PLACEHOLDER: the feel of the product in two or three sentences and who it serves.

## Colors
PLACEHOLDER: role of each color. Example: accent is the only interactive color.

## Typography
PLACEHOLDER: when each style is used; font choice rationale.

## Layout
PLACEHOLDER: grid, max content width, breakpoints, spacing rhythm.

## Elevation & Depth
PLACEHOLDER: how layers are separated (borders, tint, shadow) and when.

## Shapes
PLACEHOLDER: corner radius rules; icon style.

## Components
PLACEHOLDER: key components, their variants and states.

## Do's and Don'ts
- Do: PLACEHOLDER
- Don't: PLACEHOLDER

Optional linter: `npx @google/design.md lint DESIGN.md` downloads an npm package; run it only with user authorization.
