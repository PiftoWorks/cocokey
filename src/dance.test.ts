import { afterEach, describe, expect, it, vi } from "vitest";

// The words depend on the PC's language: pin English here, Japanese below.
vi.hoisted(() => vi.stubGlobal("navigator", { language: "en-US" }));

import {
  comboMark,
  comboText,
  comboTip,
  combosWith,
  danceHeld,
  danceTip,
  describeKey,
  listHtml,
  listTabs,
  partnersOf,
  picked,
} from "./dance";
import { label, type Context } from "./keycodes";

const MO1 = 0x5221;
const ESC = 0x29;
const J = 0x0d;
const K = 0x0e;
const L = 0x0f;

const ctx: Context = {
  tapDances: [
    // the left thumb on the keyboard at hand: nothing on tap, L1 on hold, Esc on tap-then-hold
    { onTap: 0, onHold: MO1, onDoubleTap: 0, onTapHold: ESC, termMs: 200 },
    { onTap: 0x04, onHold: 0x05, onDoubleTap: 0x06, onTapHold: 0x07, termMs: 200 },
    { onTap: 0, onHold: 0, onDoubleTap: 0, onTapHold: 0, termMs: 200 },
  ],
  combos: [
    { index: 0, keys: [J, K], output: ESC },
    { index: 2, keys: [K, L], output: MO1 },
  ],
  custom: [],
};

describe("tap dance on the key", () => {
  it("leaves out empty actions and fits in two lines", () => {
    const esc = label(ESC, ctx).text;
    expect(label(0x5700, ctx)).toEqual({
      text: `hold L1 hold\ntap+hold ${esc}`,
      cat: "dance",
      fallbacks: [`hold\nL1 hold\ntap+hold\n${esc}`, `L1\nhold\n${esc}`],
    });
    expect(label(0x5700, ctx).text).not.toContain("–");
  });

  it("shows only the first two when more actions are set", () => {
    expect(label(0x5701, ctx).text.split("\n")).toEqual(["tap a", "hold b"]);
  });

  it("falls back to the number when nothing is set", () => {
    expect(label(0x5702, ctx).text).toBe("TD2");
    expect(label(0x5709, ctx).text).toBe("TD9");
  });
});

describe("tap dance hover text and held line", () => {
  it("names all four actions, empty ones included", () => {
    expect(danceTip(0, ctx)).toBe(`tap: none\nhold: L1 while held\ndouble tap: none\ntap+hold: ${describeKey(ESC, ctx)}`);
    expect(danceTip(9, ctx)).toBeUndefined();
  });

  it("says what the held key can still do", () => {
    expect(danceHeld(0, ctx)).toBe(`hold: L1, tap+hold: ${describeKey(ESC, ctx)}`);
    expect(danceHeld(2, ctx)).toBe("");
  });
});

describe("combos", () => {
  it("marks every key a combo uses with the combo's number", () => {
    expect(comboMark(J, ctx)).toBe("0");
    expect(comboMark(K, ctx)).toBe("0,2");
    expect(comboMark(0x04, ctx)).toBeUndefined();
    expect(combosWith(0, ctx)).toEqual([]);
  });

  it("writes a combo as keys and what it sends", () => {
    expect(comboText(ctx.combos![0], ctx)).toBe(`J + K → ${describeKey(ESC, ctx)}`);
    expect(comboTip(K, ctx)).toBe(`Combo 0: J + K → ${describeKey(ESC, ctx)}\nCombo 2: K + L → L1 while held`);
  });

  it("finds the partner keys, not the keys already given", () => {
    expect([...partnersOf([J], ctx)]).toEqual([K]);
    expect([...partnersOf([K], ctx)].sort()).toEqual([J, L].sort());
    expect([...partnersOf([J, K], ctx)]).toEqual([L]);
    expect(partnersOf([0x04], ctx).size).toBe(0);
  });

  it("shows nothing for a VIA keyboard (no combos read)", () => {
    const via: Context = { tapDances: [], custom: [] };
    expect(listTabs(via)).toEqual([]);
    expect(comboMark(J, via)).toBeUndefined();
    expect(partnersOf([J], via).size).toBe(0);
  });
});

describe("the list", () => {
  it("has a tab for each kind that has entries", () => {
    expect(listTabs(ctx)).toEqual(["dance", "combo"]);
    expect(listTabs({ ...ctx, combos: [] })).toEqual(["dance"]);
  });

  it("lists every tap dance with all four actions, skipping empty ones", () => {
    const html = listHtml("dance", null, ctx);
    expect(html).toContain("<th>tap</th><th>hold</th><th>double tap</th><th>tap+hold</th>");
    expect(html).toContain('<tr data-index="0"><th>TD0</th><td class="none">none</td><td>L1 while held</td>');
    expect(html).toContain('<tr data-index="1">');
    expect(html).not.toContain('<tr data-index="2"');
  });

  it("lists combos and marks the picked row", () => {
    const html = listHtml("combo", { tab: "combo", index: 2 }, ctx);
    expect(html).toContain('<tr data-index="0"><th>0</th><td>J + K</td>');
    expect(html).toContain('<tr data-index="2" class="sel"><th>2</th><td>K + L</td><td>L1 while held</td></tr>');
    expect(html).toContain('aria-selected="true">Combo</button>');
  });

  it("lights the keys of the picked row", () => {
    expect(picked(0x5700, { tab: "dance", index: 0 }, ctx)).toBe(true);
    expect(picked(0x5701, { tab: "dance", index: 0 }, ctx)).toBe(false);
    expect(picked(K, { tab: "combo", index: 2 }, ctx)).toBe(true);
    expect(picked(J, { tab: "combo", index: 2 }, ctx)).toBe(false);
    expect(picked(J, null, ctx)).toBe(false);
  });
});

describe("Japanese words", () => {
  afterEach(() => {
    vi.stubGlobal("navigator", { language: "en-US" });
    vi.resetModules();
  });

  it("uses タップ・長押し・2回タップ・タップして長押し and the same layer words as other keys", async () => {
    vi.stubGlobal("navigator", { language: "ja-JP" });
    vi.resetModules();
    const k = await import("./keycodes");
    const d = await import("./dance");
    const esc = k.label(ESC, ctx).text;
    expect(k.label(0x5700, ctx).text).toBe(`長押し L1 押す間\nタップして長押し ${esc}`);
    expect(k.label(MO1, ctx).text).toBe("L1\n押す間");
    expect(d.danceTip(0, ctx)).toBe(`タップ: なし\n長押し: L1（押している間）\n2回タップ: なし\nタップして長押し: ${d.describeKey(ESC, ctx)}`);
    expect(d.danceHeld(0, ctx)).toBe(`長押しで L1・タップして長押しで ${d.describeKey(ESC, ctx)}`);
    expect(d.listHtml("dance", null, ctx)).toContain("<th>タップ</th><th>長押し</th><th>2回タップ</th><th>タップして長押し</th>");
  });
});
