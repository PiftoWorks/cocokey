import { beforeAll, expect, it } from "vitest";
import { updateHeldKeys } from "./held-keys";

let main = "";
beforeAll(async () => {
  const fs = await import(/* @vite-ignore */ "node:" + "fs");
  main = fs.readFileSync(new URL("./main.ts", import.meta.url), "utf8");
});

it("closes and hides the list when the last keymap is shown after unplugging", () => {
  expect(main).toMatch(/cached = info !== null;[\s\S]*?\$\("btn-list"\)\.hidden = cached \|\| !hasList;/);
  expect(main).toMatch(/if \(\(cached \|\| !hasList\) && listView\) toggleListView\(false\);/);
});

it("keeps the code from press time across a layer change and drops it on release", () => {
  const first = updateHeldKeys(new Map(), [[0, 1]], () => 0x5700);
  expect(first.get("0,1")).toBe(0x5700);
  const changedLayer = updateHeldKeys(first, [[0, 1]], () => 0x0029);
  expect(changedLayer.get("0,1")).toBe(0x5700);
  expect(updateHeldKeys(changedLayer, [], () => 0x0029).size).toBe(0);
  expect(main).toContain("heldKeys = updateHeldKeys(heldKeys, e.payload.pressed");
  expect(main).toContain('heldKeys.get(`${r},${c}`) ?? resolve(r, c, mask).kc');
});
