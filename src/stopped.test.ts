import { beforeAll, describe, expect, it, vi } from "vitest";

// The words depend on the PC's language: pin English here.
vi.hoisted(() => vi.stubGlobal("navigator", { language: "en-US" }));

import { applyStop, plateHtml, STOP_CLASS, stopReason, type StopInput, type StopView } from "./stopped";

let css = "", html = "", mainTs = "", i18n = "";
beforeAll(async () => {
  const fs = await import(/* @vite-ignore */ "node:" + "fs");
  const read = (rel: string): string => fs.readFileSync(new URL(rel, import.meta.url), "utf8");
  css = read("./styles.css");
  html = read("../index.html");
  mainTs = read("./main.ts");
  i18n = read("./i18n.ts");
});

/** The live state as the app sends it in each case (device.rs `publish`). */
const sent = {
  following: { connected: true, paused: false, notice: null },
  locked: { connected: true, paused: false, notice: "matrix-locked" },
  userPaused: { connected: false, paused: true, notice: null },
  vialHeldBack: { connected: false, paused: true, notice: "configurator-running" },
  vialStillOpen: { connected: true, paused: true, notice: "configurator-running" },
  unplugged: { connected: false, paused: false, notice: "disconnected" },
  neverConnected: { connected: false, paused: false, notice: null },
  needsDefinition: { connected: false, paused: false, notice: "definition-missing:Foo" },
};
/** After unplugging, pausing or Vial taking the keyboard, the last keymap is shown (setKeyboard(null)). */
const away = (s: Omit<StopInput, "cached">, cached = true): StopInput => ({ ...s, cached });
const live = (s: Omit<StopInput, "cached">): StopInput => ({ ...s, cached: false });

describe("why the board is stopped", () => {
  it("names the four stopped states", () => {
    expect(stopReason(live(sent.locked))).toBe("locked");
    expect(stopReason(away(sent.userPaused))).toBe("paused");
    expect(stopReason(away(sent.vialHeldBack))).toBe("vial");
    expect(stopReason(live(sent.vialStillOpen))).toBe("vial");
    expect(stopReason(away(sent.unplugged))).toBe("offline");
  });

  it("is the same without a remembered keymap (nothing drawn yet)", () => {
    expect(stopReason(away(sent.userPaused, false))).toBe("paused");
    expect(stopReason(away(sent.vialHeldBack, false))).toBe("vial");
    expect(stopReason(away(sent.neverConnected, false))).toBe("offline");
  });

  it("is not stopped while following, or while waiting for a layout file (its own message)", () => {
    expect(stopReason(live(sent.following))).toBeNull();
    expect(stopReason(away(sent.needsDefinition, false))).toBeNull();
  });

  it("shows the remembered keymap as not connected even if the state says connected", () => {
    // The keyboard event comes before the state: one frame of a cached keymap with a fresh state.
    expect(stopReason(away(sent.following))).toBe("offline");
  });
});

describe("what the plate says", () => {
  it("one short title, and what to do when the user can do something", () => {
    expect(plateHtml("locked")).toBe('<div class="plate"><b class="title">Locked</b><span class="line">Unlock it in Vial</span></div>');
    expect(plateHtml("paused")).toBe(
      '<div class="plate"><b class="title">Paused</b><button type="button" data-act="resume">Resume</button></div>',
    );
    expect(plateHtml("vial")).toBe('<div class="plate"><b class="title">Resumes when Vial is closed</b></div>');
    expect(plateHtml("offline")).toBe(
      '<div class="plate"><b class="title">Not connected</b><span class="line">Looking for a Vial keyboard…</span></div>',
    );
  });

  it("has the same words in Japanese", () => {
    for (const line of [
      '"stop.badge": "停止",',
      '"stop.locked": "ロック中",',
      '"stop.unlock": "Vial でロックを解除してください",',
      '"stop.resume": "再開",',
      '"stop.vial": "Vial を閉じると再開します",',
      '"stop.offline": "未接続",',
      '"stop.badge": "Stopped",',
    ]) {
      expect(i18n).toContain(line);
    }
  });
});

/** Stand-ins for #hud and #stop-plate. */
function view() {
  const classes = new Set<string>();
  const v: StopView & { classes: Set<string> } = {
    classes,
    hud: { classList: { toggle: (name: string, on: boolean) => (on ? classes.add(name) : classes.delete(name)) } },
    plate: { hidden: true, innerHTML: "", dataset: {} },
  };
  return v;
}

describe("dimming the board and showing the plate", () => {
  it("dims and shows the plate while stopped, and takes both away when following again", () => {
    const v = view();
    applyStop(v, "locked");
    expect(v.classes.has(STOP_CLASS)).toBe(true);
    expect(v.plate.hidden).toBe(false);
    expect(v.plate.innerHTML).toContain("Locked");
    applyStop(v, null);
    expect(v.classes.has(STOP_CLASS)).toBe(false);
    expect(v.plate.hidden).toBe(true);
    expect(v.plate.dataset.reason).toBeUndefined();
  });

  it("does not rewrite the plate on every frame (it would fade in again)", () => {
    const v = view();
    applyStop(v, "paused");
    v.plate.innerHTML = "same plate";
    applyStop(v, "paused");
    expect(v.plate.innerHTML).toBe("same plate");
    applyStop(v, "vial");
    expect(v.plate.innerHTML).toContain("Resumes when Vial is closed");
  });

  it("keeps the board readable while previewing a layer or editing parts", () => {
    const v = view();
    applyStop(v, "offline");
    applyStop(v, "offline", true);
    expect(v.classes.has(STOP_CLASS)).toBe(false);
    expect(v.plate.hidden).toBe(true);
    // Back to the live view: the plate comes back.
    applyStop(v, "offline");
    expect(v.plate.hidden).toBe(false);
    expect(v.plate.innerHTML).toContain("Not connected");
  });
});

describe("wired into the window", () => {
  it("has the plate over the middle of the board, out of the layout", () => {
    expect(html).toMatch(/<div id="board-area">[\s\S]*?<div id="stop-plate" hidden><\/div>\s*<\/div>/);
    expect(css).toMatch(/#board-area \{[^}]*position: relative;/);
    const plate = css.match(/#stop-plate \{[^}]*\}/)?.[0] ?? "";
    expect(plate).toMatch(/position: absolute;/);
    // The same box as #board-wrap, so it sits on the middle of the keys.
    expect(plate).toMatch(/inset: 0 30px 0 0;/);
    expect(plate).toMatch(/pointer-events: none;/);
    expect(css).toMatch(/#stop-plate\[hidden\] \{\s*display: none;\s*\}/);
    expect(css).toMatch(/#stop-plate button \{[^}]*pointer-events: auto;/);
    // Clicks go through the window in click-through mode: no button to press then.
    expect(css).toMatch(/#hud\.click-through #stop-plate button \{\s*display: none;\s*\}/);
  });

  it("dims the board with colour and opacity only (nothing moves)", () => {
    const dim = css.match(/#hud\.stopped #board \{[^}]*\}/)?.[0] ?? "";
    expect(dim).toMatch(/filter: grayscale\(1\);/);
    expect(dim).toMatch(/opacity: calc\(var\(--key-alpha\) \* 0\.\d+\);/);
    expect(dim).not.toMatch(/width|height|margin|padding|transform|display/);
  });

  it("fades the plate and the dimming in, and not when the user asks for less motion", () => {
    expect(css).toMatch(/#stop-plate \{[^}]*animation: plate-in 0\.2s/);
    expect(css).toMatch(/#board \{[^}]*transition: opacity 0\.2s, filter 0\.2s;/);
    expect(css).toMatch(
      /@media \(prefers-reduced-motion: reduce\) \{\s*#stop-plate \{\s*animation: none;\s*\}\s*#board \{\s*transition: none;\s*\}/,
    );
  });

  it("writes 'stopped' in vermilion where the layer number was", () => {
    expect(css).toMatch(/#layer-num\.layer-stopped \{[^}]*color: var\(--accent\);/);
    expect(mainTs).toMatch(/function showStopBadge\(\) \{\s*\$\("layer-num"\)\.textContent = t\("stop\.badge"\);\s*\$\("layer-num"\)\.className = "layer-stopped";/);
  });

  it("decides on every frame from the live state and the remembered keymap", () => {
    // `cached` is what setKeyboard(null) set when it fell back to the last keymap.
    expect(mainTs).toContain("const stop = stopReason({ connected: st.connected, cached, paused: st.paused, notice: st.notice });");
    expect(mainTs).toContain("showStop(stop, preview !== null || editingParts);");
    // The macro list and the standard keyboard are not the tracked board.
    expect(mainTs).toMatch(/if \(macroView\) \{\s*showStop\(null\);\s*renderMacroView\(\);/);
    expect(mainTs).toMatch(/if \(standard\) \{\s*showStop\(null\);\s*renderStandard\(glow\);/);
  });

  it("shows the plate instead of the empty-board text, and the badge in both cases", () => {
    expect(mainTs).toMatch(/empty\.hidden = stop !== null;/);
    expect(mainTs).toMatch(/if \(stop\) showStopBadge\(\);\s*else \{\s*\$\("layer-num"\)\.textContent = "–";/);
    expect(mainTs).toMatch(/if \(stop && preview === null\) showStopBadge\(\);\s*else \{\s*\$\("layer-num"\)\.textContent = `L\$\{shown\}`;/);
  });

  it("does not claim to follow the keyboard or its mouse layer while stopped", () => {
    expect(mainTs).toMatch(/else if \(!cached && !stop\) \{\s*status\.push\(st\.source === "firmware"[^;]*;\s*if \(st\.autoMouse\) status\.push\(t\("st\.automouse"\)\);/);
  });

  it("resumes from the plate's button like the pause switch in the menu", () => {
    expect(mainTs).toMatch(
      /\$\("stop-plate"\)\.onclick = \(e\) => \{\s*if \(\(e\.target as Element\)\.closest\('button\[data-act="resume"\]'\)\) invoke\("set_paused", \{ paused: false \}\);/,
    );
  });

  it("offers the mouse layer switch only for keyboards with a mouse layer rule", () => {
    // Charybdis / Dilemma have none any more (device.rs auto_mouse_for): no switch, no request.
    expect(mainTs).toContain('${kb?.autoMouseLayer != null ? toggle("m-automouse"');
    expect(mainTs).toContain('if (!cached && info.autoMouseLayer != null) invoke("set_auto_mouse"');
  });
});
