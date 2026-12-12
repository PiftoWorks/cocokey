import type { Store } from "./settings";

/**
 * "Check for updates" in the settings menu. The window keeps the choice and
 * tells the app at start-up and on every change; the app sends nothing to the
 * update server until it has heard from the window.
 */
export const UPDATE_CHECK_SETTING = "updateCheck";

/** On unless the saved value is exactly `false`. */
export function readUpdateCheck(store: Store): boolean {
  return store.get<unknown>(UPDATE_CHECK_SETTING, true) !== false;
}

export function saveUpdateCheck(store: Store, on: boolean): void {
  store.set(UPDATE_CHECK_SETTING, on);
}

type Invoke = (cmd: string, args: Record<string, unknown>) => Promise<unknown>;

/** Never fails: the window works the same if the app cannot be told. */
export async function sendUpdateCheck(invoke: Invoke, on: boolean): Promise<void> {
  try {
    await invoke("set_update_check", { enabled: on });
  } catch (e) {
    console.error("set_update_check failed", e);
  }
}
