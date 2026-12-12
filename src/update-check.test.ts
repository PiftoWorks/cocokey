import { beforeAll, describe, expect, it } from "vitest";

import { createStore } from "./settings";
import { noteToShow, noteVersion, readUpdateCheck, saveUpdateCheck, sendUpdateCheck } from "./update-check";

let mainTs = "", i18n = "", css = "";
beforeAll(async () => {
  const fs = await import(/* @vite-ignore */ "node:" + "fs");
  const read = (rel: string): string => fs.readFileSync(new URL(rel, import.meta.url), "utf8");
  mainTs = read("./main.ts");
  i18n = read("./i18n.ts");
  css = read("./styles.css");
});

function memoryStorage() {
  const data = new Map<string, string>();
  return { data, getItem: (k: string) => data.get(k) ?? null, setItem: (k: string, v: string) => void data.set(k, v) };
}

describe("check for updates: saved choice", () => {
  it("is on by default", () => {
    expect(readUpdateCheck(createStore(() => memoryStorage()))).toBe(true);
  });

  it("stays off at the next launch after switching it off", () => {
    const mem = memoryStorage();
    saveUpdateCheck(createStore(() => mem), false);
    expect(readUpdateCheck(createStore(() => mem))).toBe(false);
    saveUpdateCheck(createStore(() => mem), true);
    expect(readUpdateCheck(createStore(() => mem))).toBe(true);
  });

  it("is on when storage cannot be read (the default)", () => {
    const broken = createStore(() => {
      throw new Error("storage disabled");
    });
    expect(readUpdateCheck(broken)).toBe(true);
  });
});

describe("check for updates: telling the app", () => {
  it("sends the choice", async () => {
    const calls: [string, unknown][] = [];
    await sendUpdateCheck(async (cmd, args) => void calls.push([cmd, args]), false);
    expect(calls).toEqual([["set_update_check", { enabled: false }]]);
  });

  it("never fails the caller (start-up and the menu go on)", async () => {
    await expect(sendUpdateCheck(() => Promise.reject(new Error("no app")), true)).resolves.toBeUndefined();
  });
});

describe("check for updates: wiring", () => {
  it("tells the app the saved choice at start-up", () => {
    expect(mainTs).toContain("let updateCheck = readUpdateCheck(store);");
    expect(mainTs).toContain("await sendUpdateCheck(invoke, updateCheck);");
  });

  it("has a switch in the settings menu that saves and sends", () => {
    expect(mainTs).toContain('${toggle("m-update", updateCheck, t("menu.updateCheck"))}');
    expect(mainTs).toMatch(
      /\(\$\("m-update"\) as HTMLInputElement\)\.onchange = \(e\) => \{\s*updateCheck = \(e\.target as HTMLInputElement\)\.checked;\s*saveUpdateCheck\(store, updateCheck\);\s*void sendUpdateCheck\(invoke, updateCheck\);\s*\};/,
    );
  });

  it("names the switch in both languages", () => {
    expect(i18n).toContain('"menu.updateCheck": "Check for updates"');
    expect(i18n).toContain('"menu.updateCheck": "更新の確認"');
  });
});

describe("newer version note: when to show it", () => {
  const none = new Set<string>();

  it("shows a new version once", () => {
    expect(noteToShow(true, null, none, "0.2.0")).toBe("0.2.0");
    expect(noteToShow(true, "0.2.0", none, "0.2.0")).toBeNull();
    expect(noteToShow(true, null, new Set(["0.2.0"]), "0.2.0")).toBeNull();
    // A newer one than the closed note is shown.
    expect(noteToShow(true, null, new Set(["0.2.0"]), "0.3.0")).toBe("0.3.0");
    expect(noteToShow(true, "0.2.0", none, "0.3.0")).toBe("0.3.0");
  });

  it("never shows it with the setting off", () => {
    expect(noteToShow(false, null, none, "0.2.0")).toBeNull();
  });

  it("shows only a plain version number", () => {
    expect(noteVersion("0.10.0")).toBe("0.10.0");
    for (const odd of ["", "0.2", "0.2.0-beta", "<b>1.0.0</b>", " 0.2.0", 2, null, undefined, { version: "0.2.0" }]) {
      expect(noteVersion(odd)).toBeNull();
      expect(noteToShow(true, null, none, odd)).toBeNull();
    }
  });
});

describe("newer version note: wiring", () => {
  it("listens before telling the app the setting (the first answer comes after that)", () => {
    const main = mainTs.slice(mainTs.indexOf("async function main()"));
    const listenAt = main.indexOf('await listen<string>("hud://update-available"');
    expect(listenAt).toBeGreaterThan(0);
    expect(listenAt).toBeLessThan(main.indexOf("await sendUpdateCheck(invoke, updateCheck);"));
    expect(mainTs).toMatch(
      /await listen<string>\("hud:\/\/update-available", \(e\) => \{\s*const version = noteToShow\(updateCheck, updateNote, closedNotes, e\.payload\);\s*if \(version\) showUpdateNote\(version\);\s*\}\);/,
    );
  });

  it("asks for a missed note after the listener and setting are ready", () => {
    const main = mainTs.slice(mainTs.indexOf("async function main()"));
    const listener = main.indexOf('await listen<string>("hud://update-available"');
    const setting = main.indexOf("await sendUpdateCheck(invoke, updateCheck);");
    const pending = main.indexOf('invoke<string | null>("pending_update_notice")');
    expect(listener).toBeGreaterThan(0);
    expect(setting).toBeGreaterThan(listener);
    expect(pending).toBeGreaterThan(setting);
    expect(main).toContain("noteToShow(updateCheck, updateNote, closedNotes, pendingVersion)");
    expect(main).toContain("if (pendingNote) showUpdateNote(pendingNote);");
  });

  it("sets the text, not HTML, and the button opens the fixed page and closes the note", () => {
    const show = mainTs.slice(mainTs.indexOf("function showUpdateNote("), mainTs.indexOf("function closeUpdateNote("));
    expect(show).toContain('text.textContent = t("update.available").replace("{v}", version);');
    expect(show).not.toContain("innerHTML");
    expect(show).toMatch(/get\.onclick = \(\) => \{\s*invoke\("open_download_page"\)\.catch\(\(\) => \{\}\);\s*closeUpdateNote\(version\);\s*\};/);
    expect(show).toContain("close.onclick = () => closeUpdateNote(version);");
    // Never raises, shows or moves the window.
    for (const call of ["show_main", "setFocus", "win.show", "setPosition", "set_always_on_top"]) expect(show).not.toContain(call);
  });

  it("remembers a closed note in the window and in the app", () => {
    const close = mainTs.slice(mainTs.indexOf("function closeUpdateNote("));
    expect(close).toMatch(
      /closedNotes\.add\(version\);\s*updateNote = null;\s*document\.getElementById\("update-note"\)\?\.remove\(\);\s*invoke\("dismiss_update_notice", \{ version \}\)\.catch\(\(\) => \{\}\);/,
    );
  });

  it("lies over the window without pushing the keyboard (no layout shift)", () => {
    const rule = css.slice(css.indexOf("#update-note {"), css.indexOf("}", css.indexOf("#update-note {")));
    expect(rule).toContain("position: absolute;");
    expect(rule).toContain("max-width: calc(100% - 16px);");
    // Without these, a narrow window pushes the note past its right edge (seen at 260px).
    expect(rule).toContain("width: max-content;");
    expect(css).toMatch(/#update-note \.text \{\s*min-width: 0;\s*overflow: hidden;\s*text-overflow: ellipsis;/);
    expect(mainTs).toContain('$("hud").appendChild(el);');
    // The entrance (#09 toast) is not played for people who turned motion off.
    expect(css).toMatch(/@media \(prefers-reduced-motion: reduce\) \{\s*#update-note \{\s*animation: none;\s*\}\s*\}/);
  });

  it("names it in both languages", () => {
    expect(i18n).toContain('"update.available": "CoCoKey {v} is available"');
    expect(i18n).toContain('"update.available": "新しいバージョン {v} があります"');
    expect(i18n).toContain('"update.download": "Download"');
    expect(i18n).toContain('"update.download": "ダウンロード"');
    expect(i18n).toContain('"update.close": "Close"');
    expect(i18n).toContain('"update.close": "閉じる"');
  });
});
