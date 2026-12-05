---
name: Click-In
description: Project mark, desktop microSD installer, and documentation for iPadOS on the Switch OLED.
colors:
  twilight: "#110D22"
  canvas: "#141028"
  rail: "#0E0B1E"
  surface: "#191332"
  surface-raised: "#221A42"
  selection: "#271E4D"
  rule: "#2B224D"
  rule-strong: "#4D3D86"
  ink: "#F7F4FF"
  body: "#DFD8F5"
  secondary-text: "#AEA2D4"
  periwinkle: "#9D84F6"
  periwinkle-bright: "#B396FA"
  rose: "#F5A6DB"
  rose-bright: "#FFD6F1"
  on-rose: "#181031"
  light-paper: "#F8F5FE"
  light-surface: "#FFFFFF"
  light-raised: "#F1ECFB"
  light-selection: "#EFE5FC"
  light-rule: "#DDD4EE"
  light-rule-strong: "#B9A4F6"
  light-ink: "#18112D"
  light-body: "#322750"
  light-muted: "#5A4D7C"
  light-accent: "#6D4ED8"
  light-accent-deep: "#5B3CC4"
  light-iris: "#7C5EDB"
  light-rose: "#D96AB8"
  light-rose-surface: "#FDF0F9"
  light-rose-border: "#EFC6E4"
typography:
  home-title:
    fontFamily: "Sora, -apple-system, BlinkMacSystemFont, sans-serif"
    fontSize: "clamp(2.35rem, 5.2vw, 3.85rem)"
    fontWeight: 700
  page-title:
    fontFamily: "Sora, -apple-system, BlinkMacSystemFont, sans-serif"
    fontSize: "clamp(2.15rem, 4.8vw, 3.1rem)"
    fontWeight: 700
  introduction:
    fontFamily: "Sora, -apple-system, BlinkMacSystemFont, sans-serif"
    fontSize: "1.0625rem"
  heading:
    fontFamily: "Sora, -apple-system, BlinkMacSystemFont, sans-serif"
    fontSize: "1.65rem"
    fontWeight: 700
    lineHeight: 1.1
    letterSpacing: "-0.025em"
  body:
    fontFamily: "Sora, -apple-system, BlinkMacSystemFont, sans-serif"
    fontSize: "16.5px"
    lineHeight: 1.68
  label:
    fontFamily: "Sora, -apple-system, BlinkMacSystemFont, sans-serif"
    fontSize: "0.9375rem"
    fontWeight: 600
  caption:
    fontFamily: "Sora, -apple-system, BlinkMacSystemFont, sans-serif"
    fontSize: "0.875rem"
    lineHeight: 1.5
  mono:
    fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace"
    fontSize: "0.75rem"
rounded:
  inline-code: "6px"
  item: "8px"
  control: "10px"
  panel: "12px"
  stack-card: "16px"
components:
  primary-button:
    backgroundColor: "{colors.rose}"
    textColor: "{colors.on-rose}"
    rounded: "{rounded.control}"
  selected-row:
    backgroundColor: "{colors.selection}"
    textColor: "{colors.ink}"
    rounded: "{rounded.control}"
---

# Click-In

The project mark pairs two sculpted porcelain Joy-Con grips mid-snap around a frosted rose iPadOS display on the
luminous periwinkle tile from the on-device Installer icon. `.github/logo.svg` is the single vector source for the
README, docs lockups, and desktop installer. `docs/favicon.svg` simplifies the same silhouette for 16 px tabs.

Both the documentation and desktop installer open on twilight iris grounds with a porcelain light mode available.
Periwinkle and sakura rose carry active selection, tier markers, and primary controls while keeping prose high contrast.

The documentation sets headings and prose in self-hosted Sora and keeps a calm reading column inside the twilight
frame. The homepage pairs the title and guide links with a three-layer native boot stack diagram and preserves the
hardware disclaimer below it.

The desktop installer runs in GPUI with the system font and monospace device metrics. Its recessed sidebar carries the
Click-In mark and numbered wizard steps, with tinted surface elevation and highlighted borders on active selections.
Simulation scenarios and the light/dark switch live under **Simulation options** in the title bar.
