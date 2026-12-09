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

  it("draws only the actions on a 1u tap dance key, through the board drawing", () => {
    const svg = { setAttribute: () => {}, innerHTML: "" } as unknown as SVGSVGElement;
    const key = { row: 0, col: 0, x: 0, y: 0, w: 1, h: 1, name: "TD" } as KeyView["key"];
    renderBoard(svg, { width: 1, height: 1, keys: [], captions: [] } as never, [
      { key, label: label(0x5700, ctx), inherited: false, pressed: false },
    ]);
    const lines = [...svg.innerHTML.matchAll(/font-size="[\d.]+">([^<]*)<\/text>/g)].map((m) => m[1]);
    expect(lines).toEqual(["L1", "押す間", "Esc"]);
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

  it("swaps with the switch list: one hidden while the other shows", () => {
    expect(css).toMatch(/#hud\.list-mode #switches \{\s*display: none;\s*\}/);
    expect(css).toMatch(/#list-view\[hidden\] \{\s*display: none;\s*\}/);
  });

  it("is exactly as tall as the switch list, so the board keeps its size and place", () => {
    const block = (sel: string) => css.match(new RegExp(`\\n${sel} \\{([^}]*)\\}`))?.[1] ?? "";
    const height = (body: string) => body.match(/\n\s*height: (\d+)px;/)?.[1];
    const sw = block("#switches"), list = block("#list-view");
    expect(height(sw)).toBeDefined();
    expect(height(list)).toBe(height(sw));
    for (const body of [sw, list]) expect(body).toMatch(/flex: 0 0 auto;/);
    // No size that follows the window (a percentage or a min / max) on the list.
    expect(list).not.toMatch(/min-height|max-height|height: \d+%/);
    // The rows scroll inside the box; the box never grows with them.
    expect(list).toMatch(/overflow: hidden;/);
    expect(css).toMatch(/#list-view \.rows \{[^}]*overflow: auto;/);
  });

  it("is not offered where the switch list has no room (keys only, list turned off, short window)", () => {
    for (const mode of ["keys-only", "no-switches"]) {
      expect(css).toMatch(new RegExp(`#hud\\.${mode} #list-view,\\s*#hud\\.${mode} #btn-list[,\\s][^{]*\\{\\s*display: none;`));
    }
    expect(css).toMatch(/@media \(max-height: 240px\) \{\s*#switches,\s*#list-view,\s*#btn-list \{\s*display: none;/);
    // Closed in those modes too, so no key stays lit by a list that cannot be seen.
    expect(mainTs).toMatch(/if \(listView && !listHasRoom\(\)\) toggleListView\(false\);/);
    expect(mainTs).toMatch(/function listHasRoom\(\)[^}]*!keysOnly && showSwitches && !matchMedia\("\(max-height: 240px\)"\)\.matches/);
  });

  it("keeps the list while the last keymap is shown for an unplugged keyboard", () => {
    // setKeyboard(null) reads the saved keymap back; the button only goes when nothing was saved.
    expect(mainTs).toMatch(/if \(!info\) \{\s*layout = null;\s*\$\("btn-list"\)\.hidden = true;\s*if \(listView\) toggleListView\(false\);/);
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

describe("pause: wiring", () => {
  it("shows the user's own pause, not the one while Vial is open", () => {
    expect(mainTs).toContain('toggle("m-pause", !!st.userPaused, t("menu.pause"), "hint.pause")');
  });

  it("says the pause is for Vial and VIA in a browser (the desktop Vial pauses by itself)", () => {
    expect(i18n).toContain('"hint.pause": "When using Vial or VIA in a browser",');
    expect(i18n).toContain('"hint.pause": "ブラウザで Vial・VIA を使うとき",');
  });
});
