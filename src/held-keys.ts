/** Keep the keycode seen at the start of each press until that key is released. */
export function updateHeldKeys(
  previous: ReadonlyMap<string, number>,
  pressed: readonly (readonly [number, number])[],
  codeAtPress: (row: number, col: number) => number,
): Map<string, number> {
  const next = new Map<string, number>();
  for (const [row, col] of pressed) {
    const position = `${row},${col}`;
    next.set(position, previous.get(position) ?? codeAtPress(row, col));
  }
  return next;
}
