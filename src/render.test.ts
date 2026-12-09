import { beforeAll, describe, expect, it, vi } from "vitest";

vi.hoisted(() => vi.stubGlobal("navigator", { language: "ja-JP" }));

import { label, type Context } from "./keycodes";
import { pickText, renderBoard, type KeyView } from "./render";

const ctx: Context = {
  tapDances: [
    { onTap: 0, onHold: 0x5221, onDoubleTap: 0, onTapHold: 0x29, termMs: 200 },
    { onTap: 0x04, onHold: 0x5221, onDoubleTap: 0, onTapHold: 0, termMs: 200 },
  ],
  custom: [],
};

/** A 1u key as drawn (0.035 inset on each side). */
const ONE_U = 1 - 0.07;

describe("tap dance text on narrow keys (Japanese)", () => {
  const texts = (kc: number) => {
    const l = label(kc, ctx);
    return [l.text, ...(l.fallbacks ?? [])];
  };

  it("keeps word and action on one line when the key is wide enough", () => {
    expect(pickText(texts(0x5700), 4 - 0.07, ONE_U)).toBe("長押し L1 押す間\nタップして長押し Esc");
  });

  it("puts the word above the action when one line would be cut (1.5u)", () => {
    expect(pickText(texts(0x5701), 1.5 - 0.07, ONE_U)).toBe("タップ\na\n長押し\nL1 押す間");
    expect(pickText(texts(0x5700), 2 - 0.07, ONE_U)).toBe("長押し\nL1 押す間\nタップして長押し\nEsc");
  });

  it("shows only the actions, drawn like other keys, when even that would be cut (1u)", () => {
    expect(pickText(texts(0x5701), ONE_U, ONE_U)).toBe("a\nL1\n押す間");
    expect(pickText(texts(0x5700), ONE_U, ONE_U)).toBe("L1\n押す間\nEsc");
  });

  it("leaves other keys alone", () => {
    expect(label(0x04, ctx).fallbacks).toBeUndefined();
  });
});

describe("combo marks and lighting on the board", () => {
  it("draws the combo number in the corner and the partner / picked classes", () => {
    const svg = { setAttribute: () => {}, innerHTML: "" } as unknown as SVGSVGElement;
    const key = (col: number) => ({ row: 0, col, x: col, y: 0, w: 1, h: 1, name: `K${col}` }) as KeyView["key"];
    const views: KeyView[] = [
      { key: key(0), label: { text: "J", cat: "alpha" }, inherited: false, pressed: true, mark: "0" },
      { key: key(1), label: { text: "K", cat: "alpha" }, inherited: false, pressed: false, mark: "0,2", partner: true },
      { key: key(2), label: { text: "L", cat: "alpha" }, inherited: false, pressed: false, lit: true },
    ];
    renderBoard(svg, { width: 3, height: 1, keys: [], captions: [] } as never, views);
    expect(svg.innerHTML).toContain('<text class="mark" x="0.895" y="0.225">0</text>');
    expect(svg.innerHTML).toContain(">0,2</text>");
    expect(svg.innerHTML).toMatch(/class="key cat-alpha\s+partner\s*" data-key="0,1"/);
    expect(svg.innerHTML).toMatch(/class="key cat-alpha\s+lit" data-key="0,2"/);
    expect(svg.innerHTML.match(/class="mark"/g)).toHaveLength(2);
  });
});

// Source text for the wiring checks (vitest hands CSS imports over empty).
let css = "", html = "", mainTs = "", i18n = "";
beforeAll(async () => {
  const fs = await import(/* @vite-ignore */ "node:" + "fs");
  const read = (rel: string): string => fs.readFileSync(new URL(rel, import.meta.url), "utf8");
  css = read("./styles.css");
  html = read("../index.html");
  mainTs = read("./main.ts");
  i18n = read("./i18n.ts");
});

describe("tap dance / combo list: wiring", () => {
  it("has the button (hidden until a keyboard has something to list) and the list", () => {
    expect(html).toContain('<button id="btn-list" class="tool" title="" hidden></button>');
    expect(html).toContain('<section id="list-view" hidden></section>');
    // .tool sets display: grid, which would show a hidden button.
    expect(css).toMatch(/\.tool\[hidden\] \{\s*display: none;\s*\}/);
  });

  it("takes the place of the switch list, so the board does not move when it opens", () => {
    expect(css).toMatch(/#hud\.list-mode #switches \{\s*display: none;\s*\}/);
    expect(css).toMatch(/#list-view\[hidden\] \{\s*display: none;\s*\}/);
  });

  it("opens with a short movement, none when the PC asks for less motion", () => {
    expect(css).toMatch(/#list-view \{[^}]*animation: list-in 0\.18s/);
    expect(css).toMatch(/@media \(prefers-reduced-motion: reduce\) \{\s*#list-view \{\s*animation: none;/);
  });

  it("closes with Esc, from the window and from any keyboard", () => {
    expect(mainTs).toMatch(/function closeTemporaryModes\(\) \{[^}]*if \(listView\) toggleListView\(false\);/);
    expect(mainTs).toContain("if (editingParts || macroView || listView || preview !== null");
  });

  it("names the button and the tabs in both languages", () => {
    for (const k of ["list.tip", "list.dance", "list.combo", "list.keys", "list.output", "td.tap", "td.hold", "td.double", "td.tapHold", "td.none", "combo.n"]) {
      expect(i18n.split(`"${k}":`).length - 1, k).toBe(2);
    }
  });
});
