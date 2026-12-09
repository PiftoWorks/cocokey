// Tap dances and combos: the hover text, the line shown while a tap dance key
// is held, which keys a combo uses, and the list opened from the header.

import { isJapanese, t } from "./i18n";
import { DANCE_FIELDS, KC_NO, danceActions, label, layerEffect, type Combo, type Context } from "./keycodes";

export const TD_BASE = 0x5700;

export function isDance(kc: number): boolean {
  return kc >= TD_BASE && kc <= TD_BASE + 0xff;
}

/** A key's name for combos and lists: letters in capitals, e.g. "J". */
export function keyName(kc: number, ctx: Context): string {
  const l = label(kc, { ...ctx, shift: false });
  if (l.cat === "alpha") return l.text.toUpperCase();
  return l.text.replace(/\n/g, " ");
}

/** A keycode in full words: "L1（押している間）" for layer keys, "なし" for none. */
export function describeKey(kc: number, ctx: Context): string {
  if (kc === KC_NO) return t("td.none");
  const e = layerEffect(kc);
  if (e && e.kind !== "lt" && e.kind !== "lm") return `L${e.layer}${isJapanese ? "" : " "}${t(`k.${e.kind}`)}`;
  return keyName(kc, ctx);
}

/** Hover text of a tap dance key: all four actions, nothing left out. */
export function danceTip(index: number, ctx: Context): string | undefined {
  const td = ctx.tapDances[index];
  if (!td) return undefined;
  return DANCE_FIELDS.map(([g, f]) => `${t(`td.${g}`)}: ${describeKey(td[f], ctx)}`).join("\n");
}

/** The line shown while a tap dance key is held, e.g. "長押しで L1・タップして長押しで Esc". */
export function danceHeld(index: number, ctx: Context): string {
  const td = ctx.tapDances[index];
  if (!td) return "";
  return danceActions(td)
    .map((a) => {
      const e = layerEffect(a.kc);
      // Holding is what the user is doing already: "L1" says enough.
      const what = e?.kind === "mo" ? `L${e.layer}` : describeKey(a.kc, ctx);
      return t("td.when").replace("{g}", t(`td.${a.gesture}`)).replace("{a}", what);
    })
    .join(t("td.sep"));
}

/** The combos that use this keycode. */
export function combosWith(kc: number, ctx: Context): Combo[] {
  if (kc === KC_NO) return [];
  return (ctx.combos ?? []).filter((c) => c.keys.includes(kc));
}

/** "J + K → Esc". */
export function comboText(c: Combo, ctx: Context): string {
  return `${c.keys.map((k) => keyName(k, ctx)).join(" + ")} → ${describeKey(c.output, ctx)}`;
}

/** The number in the corner of a key that a combo uses, e.g. "0" or "0,3". */
export function comboMark(kc: number, ctx: Context): string | undefined {
  const list = combosWith(kc, ctx);
  return list.length ? list.map((c) => c.index).join(",") : undefined;
}

/** Hover lines for the combos a key belongs to. */
export function comboTip(kc: number, ctx: Context): string | undefined {
  const list = combosWith(kc, ctx);
  if (!list.length) return undefined;
  return list.map((c) => `${t("combo.n").replace("{n}", String(c.index))}: ${comboText(c, ctx)}`).join("\n");
}

/**
 * The other keys (keycodes) that can be pressed together with these keys to
 * make a combo. The given keys themselves are not included.
 */
export function partnersOf(kcs: Iterable<number>, ctx: Context): Set<number> {
  const given = new Set(kcs);
  const out = new Set<number>();
  for (const c of ctx.combos ?? []) {
    if (!c.keys.some((k) => given.has(k))) continue;
    for (const k of c.keys) if (!given.has(k)) out.add(k);
  }
  return out;
}

// ---------------------------------------------------------------- the list

export type ListTab = "dance" | "combo";

/** A row picked in the list: its keys light up on the board. */
export interface ListPick {
  tab: ListTab;
  index: number;
}

function danceRows(ctx: Context): number[] {
  return ctx.tapDances.map((td, i) => (danceActions(td).length ? i : -1)).filter((i) => i >= 0);
}

/** Tabs that have something to show. A VIA keyboard has neither. */
export function listTabs(ctx: Context): ListTab[] {
  const tabs: ListTab[] = [];
  if (danceRows(ctx).length) tabs.push("dance");
  if ((ctx.combos ?? []).length) tabs.push("combo");
  return tabs;
}

/** Whether a key with this keycode belongs to the picked row. */
export function picked(kc: number, pick: ListPick | null, ctx: Context): boolean {
  if (!pick || kc === KC_NO) return false;
  if (pick.tab === "dance") return kc === TD_BASE + pick.index;
  return (ctx.combos ?? []).some((c) => c.index === pick.index && c.keys.includes(kc));
}

function esc(s: string): string {
  return s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]!);
}

/** The list's contents: tabs, then a table of every tap dance or combo. */
export function listHtml(tab: ListTab, pick: ListPick | null, ctx: Context): string {
  const tabs = listTabs(ctx)
    .map((x) => `<button role="tab" data-tab="${x}" aria-selected="${x === tab}">${esc(t(`list.${x}`))}</button>`)
    .join("");
  const sel = (i: number) => (pick?.tab === tab && pick.index === i ? ' class="sel"' : "");
  let table: string;
  if (tab === "dance") {
    const head = DANCE_FIELDS.map(([g]) => `<th>${esc(t(`td.${g}`))}</th>`).join("");
    const rows = danceRows(ctx).map((i) => {
      const td = ctx.tapDances[i];
      const cells = DANCE_FIELDS.map(([, f]) => `<td${td[f] === KC_NO ? ' class="none"' : ""}>${esc(describeKey(td[f], ctx))}</td>`).join("");
      return `<tr data-index="${i}"${sel(i)}><th>TD${i}</th>${cells}</tr>`;
    });
    table = `<table><thead><tr><th></th>${head}</tr></thead><tbody>${rows.join("")}</tbody></table>`;
  } else {
    const rows = (ctx.combos ?? []).map(
      (c) =>
        `<tr data-index="${c.index}"${sel(c.index)}><th>${c.index}</th>` +
        `<td>${esc(c.keys.map((k) => keyName(k, ctx)).join(" + "))}</td><td>${esc(describeKey(c.output, ctx))}</td></tr>`,
    );
    table =
      `<table><thead><tr><th></th><th>${esc(t("list.keys"))}</th><th>${esc(t("list.output"))}</th></tr></thead>` +
      `<tbody>${rows.join("")}</tbody></table>`;
  }
  return `<div class="tabs" role="tablist">${tabs}</div><div class="rows">${table}</div>`;
}
