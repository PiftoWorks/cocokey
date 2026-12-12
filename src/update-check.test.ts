import { beforeAll, describe, expect, it } from "vitest";

import { createStore } from "./settings";
import { readUpdateCheck, saveUpdateCheck, sendUpdateCheck } from "./update-check";

let mainTs = "", i18n = "";
beforeAll(async () => {
  const fs = await import(/* @vite-ignore */ "node:" + "fs");
  const read = (rel: string): string => fs.readFileSync(new URL(rel, import.meta.url), "utf8");
  mainTs = read("./main.ts");
  i18n = read("./i18n.ts");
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
    expect(mainTs).toContain("void sendUpdateCheck(invoke, updateCheck);");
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
