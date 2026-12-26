import { t } from "./i18n";

/**
 * Times when the board cannot follow the keyboard: locked in Vial, paused by
 * the user, Vial / VIA open, or not connected. The board is then dimmed, a
 * plate in its middle says why and the layer badge reads "stopped", so this is
 * seen without hovering the top bar.
 */
export type StopReason = "locked" | "vial" | "paused" | "connecting" | "offline";

/** On #hud while stopped: dims the board (styles.css). */
export const STOP_CLASS = "stopped";

export interface StopInput {
  connected: boolean;
  /** Showing the keymap remembered from the last connection. */
  cached: boolean;
  /** Not talking to the keyboard: paused by the user, or Vial / VIA is open. */
  paused: boolean;
  notice: string | null;
  /** End of the short connection attempt after Resume, in milliseconds. */
  connectingUntil?: number;
  now?: number;
}

/** Why the board is not following the keyboard right now, or null. */
export function stopReason(i: StopInput): StopReason | null {
  // A keyboard waiting for its layout file has its own message (#empty).
  if (i.notice?.startsWith("definition-missing:")) return null;
  if (i.notice === "configurator-running") return "vial";
  const connecting = (i.connectingUntil ?? 0) > (i.now ?? Date.now());
  if (i.paused && !connecting) return "paused";
  if (i.connected && i.notice === "matrix-locked") return "locked";
  if (!i.connected || i.cached) {
    if (i.notice !== "disconnected" && connecting) return "connecting";
    return "offline";
  }
  return null;
}

/**
 * The same, while the standard keyboard is shown. It also stands in for
 * keyboards the app cannot track, so having none connected is not a stop there.
 */
export function standardStop(reason: StopReason | null): StopReason | null {
  return reason === "offline" || reason === "connecting" ? null : reason;
}

const esc = (s: string) => s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]!);

/** What the plate says for each reason. */
export function plateHtml(reason: StopReason): string {
  const title = (s: string) => `<b class="title">${esc(s)}</b>`;
  const line = (s: string) => `<span class="line">${esc(s)}</span>`;
  const body =
    reason === "locked" ? title(t("stop.locked")) + line(t("stop.unlock"))
    : reason === "paused" ? title(t("st.paused")) + `<button type="button" data-act="resume">${esc(t("stop.resume"))}</button>`
    : reason === "vial" ? title(t("stop.vial"))
    : reason === "connecting" ? `<span class="connecting"><span class="spinner" aria-hidden="true"></span>${title(t("stop.connecting"))}</span>`
    : title(t("stop.offline")) + line(t("st.searching"));
  return `<div class="plate">${body}</div>`;
}

/** The parts of the window the stopped look touches (real elements in main.ts). */
export interface StopView {
  hud: { classList: { toggle(name: string, force: boolean): unknown } };
  plate: { hidden: boolean; innerHTML: string; dataset: Record<string, string | undefined> };
}

/**
 * Dim the board and show the plate, or take both away. `quiet` while the user
 * looks at another layer or edits the key parts: the board stays readable.
 * The plate is only rewritten when the reason changes, so it does not fade in
 * again on every frame.
 */
export function applyStop(v: StopView, reason: StopReason | null, quiet = false): void {
  if (reason === null || quiet) {
    v.hud.classList.toggle(STOP_CLASS, false);
    v.plate.hidden = true;
    delete v.plate.dataset.reason;
    return;
  }
  v.hud.classList.toggle(STOP_CLASS, true);
  v.plate.hidden = false;
  if (v.plate.dataset.reason !== reason) {
    v.plate.dataset.reason = reason;
    v.plate.innerHTML = plateHtml(reason);
  }
}
