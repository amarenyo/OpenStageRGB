#!/usr/bin/env node
/**
 * OpenStageRGB UI Quality Gate
 * Deterministic, zero-dependency checks enforcing:
 *   1. JS syntax validity across ui/*.js
 *   2. W3C DTCG two-tier token parity + WCAG 2.1/2.2 AA contrast ratios
 *   3. Zero raw color sprawl outside Tier 1 primitives & zero inline styles in HTML
 *   4. 100% CSS Logical Properties (no physical left/right layout properties)
 *   5. Accessibility, semantic HTML5, reduced-motion, focus visibility & zero .blur() calls
 */

import fs from "node:fs";
import path from "node:path";
import { execFileSync } from "node:child_process";

const ROOT = process.cwd();
const UI_DIR = path.join(ROOT, "ui");

const errors = [];
const passed = [];

function fail(check, detail) {
  errors.push(`[FAIL] ${check}: ${detail}`);
}

function ok(check, detail) {
  passed.push(`[PASS] ${check}: ${detail}`);
}

function readUtf8(relPath) {
  return fs.readFileSync(path.join(ROOT, relPath), "utf8");
}

// ---------------------------------------------------------------------------
// 1. JS Syntax Checks
// ---------------------------------------------------------------------------
const jsFiles = ["ui/app.js", "ui/stage.js", "ui/timeline.js", "ui/monitor_editor.js"];
for (const rel of jsFiles) {
  try {
    execFileSync(process.execPath, ["--check", path.join(ROOT, rel)], { stdio: "pipe" });
    ok("JS Syntax", `${rel} valid`);
  } catch (err) {
    fail("JS Syntax", `${rel} failed node --check: ${err.stderr?.toString() || err.message}`);
  }
}

// ---------------------------------------------------------------------------
// 2. Two-Tier Design Token Parity & WCAG 2.1/2.2 AA Contrast Verification
// ---------------------------------------------------------------------------
const tokens = JSON.parse(readUtf8("ui/tokens.json"));
const cssRaw = readUtf8("ui/styles.css");
const htmlRaw = readUtf8("ui/index.html");
const appJsRaw = readUtf8("ui/app.js");

function resolveTokenRef(ref, rootObj) {
  const m = String(ref).match(/^\{(.+)\}$/);
  if (!m) return ref;
  const parts = m[1].split(".");
  let cur = rootObj;
  for (const p of parts) {
    if (cur && Object.prototype.hasOwnProperty.call(cur, p)) {
      cur = cur[p];
    } else {
      return null;
    }
  }
  return cur && typeof cur === "object" && "$value" in cur ? cur.$value : cur;
}

function parseColor(str) {
  const s = String(str).trim();
  const hex = s.match(/^#([0-9a-fA-F]{6})$/);
  if (hex) {
    const v = hex[1];
    return {
      r: parseInt(v.slice(0, 2), 16),
      g: parseInt(v.slice(2, 4), 16),
      b: parseInt(v.slice(4, 6), 16),
      a: 1,
    };
  }
  const rgba = s.match(/^rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)(?:\s*,\s*([0-9.]+))?\s*\)$/);
  if (rgba) {
    return {
      r: Number(rgba[1]),
      g: Number(rgba[2]),
      b: Number(rgba[3]),
      a: rgba[4] !== undefined ? Number(rgba[4]) : 1,
    };
  }
  return null;
}

function compositeOver(fg, bg) {
  const a = fg.a ?? 1;
  return {
    r: Math.round(fg.r * a + bg.r * (1 - a)),
    g: Math.round(fg.g * a + bg.g * (1 - a)),
    b: Math.round(fg.b * a + bg.b * (1 - a)),
    a: 1,
  };
}

function relLuminance({ r, g, b }) {
  const lin = [r, g, b].map((c) => {
    const s = c / 255;
    return s <= 0.04045 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
  });
  return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
}

function contrastRatio(c1, c2) {
  const l1 = relLuminance(c1);
  const l2 = relLuminance(c2);
  const hi = Math.max(l1, l2);
  const lo = Math.min(l1, l2);
  return (hi + 0.05) / (lo + 0.05);
}

const semanticVars = tokens.semantic?.cssVariables || {};
let missingCssVars = 0;
for (const varName of Object.keys(semanticVars)) {
  const escaped = varName.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  if (!new RegExp(`${escaped}\\s*:`).test(cssRaw)) {
    fail("Token Parity", `${varName} defined in ui/tokens.json is missing from ui/styles.css`);
    missingCssVars++;
  }
}
if (missingCssVars === 0) {
  ok("Token Parity", `All ${Object.keys(semanticVars).length} semantic tokens present in ui/styles.css`);
}

const contrastChecks = tokens.semantic?.contrastChecks || [];
let contrastFailures = 0;
for (const chk of contrastChecks) {
  const fgRaw = resolveTokenRef(semanticVars[chk.fg], tokens);
  const bgRaw = resolveTokenRef(semanticVars[chk.bg], tokens);
  let fgCol = parseColor(fgRaw);
  let bgCol = parseColor(bgRaw);
  if (!fgCol || !bgCol) {
    fail("WCAG Contrast", `Unable to parse colors for "${chk.label}" (${chk.fg}=${fgRaw}, ${chk.bg}=${bgRaw})`);
    contrastFailures++;
    continue;
  }
  if (bgCol.a < 1) {
    const backdropRef = chk.backdrop ? semanticVars[chk.backdrop] : semanticVars["--surface-panel"];
    const backdropCol = parseColor(resolveTokenRef(backdropRef, tokens));
    bgCol = compositeOver(bgCol, backdropCol);
  }
  if (fgCol.a < 1) {
    fgCol = compositeOver(fgCol, bgCol);
  }
  const ratio = contrastRatio(fgCol, bgCol);
  if (ratio < chk.minRatio) {
    fail("WCAG Contrast", `"${chk.label}" ratio ${ratio.toFixed(2)}:1 < required ${chk.minRatio}:1`);
    contrastFailures++;
  }
}
if (contrastFailures === 0) {
  ok("WCAG Contrast", `All ${contrastChecks.length} semantic contrast pairs meet WCAG AA`);
}

// ---------------------------------------------------------------------------
// 3. Zero Raw Color Sprawl & Zero Inline Styles
// ---------------------------------------------------------------------------
const cssNoComments = cssRaw.replace(/\/\*[\s\S]*?\*\//g, "");
const tier2Index = cssRaw.indexOf("/* === TIER 2: SEMANTIC TOKENS === */");
if (tier2Index === -1) {
  fail("Token Structure", "Missing Tier 2 marker in ui/styles.css");
} else {
  const afterPrimitives = cssRaw.slice(tier2Index).replace(/\/\*[\s\S]*?\*\//g, "");
  const rawColorMatches = afterPrimitives.match(/(#[0-9a-fA-F]{3,8}\b|\brgba?\s*\(|\bhsla?\s*\()/gi) || [];
  if (rawColorMatches.length > 0) {
    fail("No Raw Colors", `Found ${rawColorMatches.length} raw color literals outside Tier 1 primitives: ${rawColorMatches.slice(0, 5).join(", ")}`);
  } else {
    ok("No Raw Colors", "Zero hex/rgb/rgba/hsl literals outside Tier 1 primitive tokens");
  }
}

const inlineStyleMatches = htmlRaw.match(/\sstyle\s*=/gi) || [];
if (inlineStyleMatches.length > 0) {
  fail("HTML Cleanliness", `Found ${inlineStyleMatches.length} inline style= attribute(s) in ui/index.html`);
} else {
  ok("HTML Cleanliness", "Zero inline style= attributes in ui/index.html");
}

// ---------------------------------------------------------------------------
// 4. 100% CSS Logical Properties
// ---------------------------------------------------------------------------
const physicalPropRe = /\b(margin-left|margin-right|padding-left|padding-right|border-left|border-right)\s*:|text-align\s*:\s*(left|right)\b/gi;
const physMatches = cssNoComments.match(physicalPropRe) || [];
if (physMatches.length > 0) {
  fail("CSS Logical Properties", `Found ${physMatches.length} physical directional CSS rule(s): ${physMatches.join(", ")}`);
} else {
  ok("CSS Logical Properties", "Zero physical left/right layout properties in ui/styles.css");
}

// ---------------------------------------------------------------------------
// 5. Accessibility, Semantics, Focus, Reduced Motion & Anti-Patterns
// ---------------------------------------------------------------------------
if (!/@media\s*\(\s*prefers-reduced-motion\s*:\s*reduce\s*\)/.test(cssNoComments)) {
  fail("Reduced Motion", "Missing @media (prefers-reduced-motion: reduce) in ui/styles.css");
} else {
  ok("Reduced Motion", "@media (prefers-reduced-motion: reduce) present");
}

if (!/:focus-visible/.test(cssNoComments)) {
  fail("Focus Ring", "Missing :focus-visible styling in ui/styles.css");
} else if (/outline\s*:\s*(none|0)\b/i.test(cssNoComments)) {
  fail("Focus Ring", "Found forbidden outline: none / outline: 0 in ui/styles.css");
} else {
  ok("Focus Ring", "High-contrast :focus-visible present with zero outline: none");
}

const mainMatches = htmlRaw.match(/<main\b/gi) || [];
if (mainMatches.length !== 1) {
  fail("Landmarks", `Expected exactly 1 <main> landmark in ui/index.html, found ${mainMatches.length}`);
} else {
  ok("Landmarks", "Single <main> landmark enforced");
}

if (!/<a\b[^>]*href="#mainContent"[^>]*class="skip-link"/i.test(htmlRaw) && !/<a\b[^>]*class="skip-link"[^>]*href="#mainContent"/i.test(htmlRaw)) {
  fail("Skip Link", "Missing skip link to #mainContent");
} else {
  ok("Skip Link", "Skip-to-content link present");
}

const h1Count = (htmlRaw.match(/<h1\b/gi) || []).length;
const fakeHeadings = (htmlRaw.match(/<span\b[^>]*class="[^"]*section-label/gi) || []).length;
const highHeadings = (htmlRaw.match(/<h[456]\b/gi) || []).length;
if (h1Count !== 1 || fakeHeadings > 0 || highHeadings > 0) {
  fail("Heading Hierarchy", `h1Count=${h1Count}, fakeHeadings=${fakeHeadings}, skippedHighHeadings=${highHeadings}`);
} else {
  ok("Heading Hierarchy", "Valid <h1>/<h2>/<h3> hierarchy with zero fake section-label spans");
}

const inlineEvents = htmlRaw.match(/\son[a-z]+\s*=/gi) || [];
if (inlineEvents.length > 0) {
  fail("HTML Cleanliness", `Found inline event handler(s): ${inlineEvents.join(", ")}`);
}

const buttonTags = htmlRaw.match(/<button\b[^>]*>/gi) || [];
const missingTypeBtns = buttonTags.filter((tag) => !/\btype\s*=\s*["']?(button|submit|reset)/i.test(tag));
if (missingTypeBtns.length > 0) {
  fail("Button Type", `${missingTypeBtns.length} <button> tag(s) missing explicit type=: ${missingTypeBtns[0]}`);
} else {
  ok("Button Type", `All ${buttonTags.length} static <button> elements declare explicit type=`);
}

// Form label association check for <input> and <select>
const labelFors = new Set(Array.from(htmlRaw.matchAll(/<label\b[^>]*\bfor\s*=\s*"([^"]+)"/gi), (m) => m[1]));
const wrappedControlIds = new Set(
  Array.from(htmlRaw.matchAll(/<label\b[^>]*>[\s\S]*?<(?:input|select|textarea)\b[^>]*\bid\s*=\s*"([^"]+)"/gi), (m) => m[1])
);
const controls = Array.from(htmlRaw.matchAll(/<(input|select|textarea)\b([^>]*)>/gi));
const unlabeled = [];
for (const [, tag, attrs] of controls) {
  const idMatch = attrs.match(/\bid\s*=\s*"([^"]+)"/i);
  const id = idMatch ? idMatch[1] : null;
  const hasAria = /\baria-label(?:ledby)?\s*=\s*"[^"]+"/i.test(attrs);
  if (hasAria || (id && (labelFors.has(id) || wrappedControlIds.has(id)))) continue;
  unlabeled.push(`<${tag} id="${id || "(none)"}">`);
}
if (unlabeled.length > 0) {
  fail("Form Labels", `Unlabeled form control(s): ${unlabeled.join(", ")}`);
} else {
  ok("Form Labels", `All ${controls.length} static form controls have explicit labels`);
}

// WAI-ARIA Tabs & Dialogs
const hasTablist = /role="tablist"/.test(htmlRaw);
const tabMatches = htmlRaw.match(/role="tab"/g) || [];
const panelMatches = htmlRaw.match(/role="tabpanel"/g) || [];
if (!hasTablist || tabMatches.length !== 5 || panelMatches.length !== 5) {
  fail("ARIA Tabs", `Expected 1 tablist, 5 tabs, 5 tabpanels; got tabs=${tabMatches.length}, panels=${panelMatches.length}`);
} else {
  ok("ARIA Tabs", "WAI-ARIA tablist / 5 tabs / 5 tabpanels configured");
}

for (const modalId of ["setupModal", "confirmModal"]) {
  const m = htmlRaw.match(new RegExp(`<div\\b[^>]*id="${modalId}"[^>]*>`, "i"));
  if (!m) {
    fail("ARIA Dialog", `Missing modal #${modalId}`);
  } else {
    const tag = m[0];
    const hasAttrs =
      /role="dialog"/.test(tag) &&
      /aria-modal="true"/.test(tag) &&
      /aria-labelledby="[^"]+"/.test(tag) &&
      /aria-describedby="[^"]+"/.test(tag);
    if (!hasAttrs) {
      fail("ARIA Dialog", `Modal #${modalId} missing role="dialog"/aria-modal/aria-labelledby/aria-describedby`);
    } else {
      ok("ARIA Dialog", `Modal #${modalId} has full ARIA dialog contract`);
    }
  }
}

// Zero .blur() focus destruction in ui/app.js
const blurCalls = appJsRaw.match(/\.\s*blur\s*\(/g) || [];
if (blurCalls.length > 0) {
  fail("Focus Integrity", `Found ${blurCalls.length} .blur() call(s) in ui/app.js that destroy keyboard focus`);
} else {
  ok("Focus Integrity", "Zero .blur() focus-stripping calls in ui/app.js");
}

// Print report
for (const line of passed) console.log(line);
for (const line of errors) console.error(line);

if (errors.length > 0) {
  console.error(`\nUI Quality Gate FAILED with ${errors.length} error(s).`);
  process.exit(1);
}
console.log(`\nUI Quality Gate PASSED (${passed.length} checks).`);
