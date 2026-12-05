import { chromeInk, floatingBarLayout, ink, shape, space } from "../ui";

export const APPEARANCE_PREVIEW_FROST = "appearancePreview";

export const appearancePreviewLayout = {
  height: 184,
  radius: shape.card,
  pad: space.l,
  heading: 14,
  headingWidth: "56%",
  rule: 1,
  line: 8,
  lineGap: space.s,
  lineWidths: ["88%", "94%", "70%"],
  band: 72,
  barSide: space.m,
  barBottom: space.m,
  barGap: space.s,
  control: floatingBarLayout.control,
  glyph: floatingBarLayout.glyph,
  menuGlyph: floatingBarLayout.menuSymbol,
  linkShare: 0.45,
  lockScale: 0.7,
} as const;

export const appearancePreviewInk = {
  light: { page: "#FFFFFF", heading: "rgba(0,0,0,0.78)", line: "rgba(0,0,0,0.09)", rule: "rgba(0,0,0,0.12)" },
  dark: { page: "#1C1C1E", heading: "rgba(255,255,255,0.86)", line: "rgba(255,255,255,0.13)", rule: "rgba(255,255,255,0.16)" },
} as const;

export const stylePictureLayout = {
  height: 96,
  radius: shape.control,
  ring: 2.5,
  ringGap: 3,
  pad: space.s,
  line: 6,
  lineGap: space.xs,
  band: 40,
  bar: 24,
  barSide: space.s,
  barBottom: space.s,
  gap: space.l,
  labelGap: space.s,
  check: 22,
  checkGlyph: 13,
  checkRing: 1.5,
  rowPad: space.m,
  tintShare: 0.18,
  pressedOpacity: 0.6,
  disabledOpacity: 0.4,
} as const;

export const stylePictureInk = {
  light: { glass: "rgba(255,255,255,0.5)", glassRim: "rgba(255,255,255,0.92)", glassShadow: "0px 1px 5px rgba(0,0,0,0.16)", classic: chromeInk.light.surface, classicEdge: chromeInk.light.edge },
  dark: { glass: "rgba(58,58,60,0.5)", glassRim: "rgba(255,255,255,0.24)", glassShadow: "0px 1px 5px rgba(0,0,0,0.4)", classic: chromeInk.dark.surface, classicEdge: chromeInk.dark.edge },
  checkInk: ink.white,
  unselectedRing: ink.clear,
} as const;

export const APPEARANCE_PREVIEW_WORDS = {
  preview: "Preview",
  style: "Interface style",
  sampleHost: "ardia.dev",
} as const;
