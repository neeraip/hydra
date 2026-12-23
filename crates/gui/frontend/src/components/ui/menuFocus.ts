/**
 * Which item of an open menu a key moves focus to, or null when the key is
 * not one that moves.
 *
 * `count` is how many items can take focus and `at` which of them has it,
 * -1 for none. The arrows go round: past either end is the other one.
 */
export function menuFocusIndex(
  key: string,
  at: number,
  count: number,
): number | null {
  if (count === 0) return null;
  switch (key) {
    case "ArrowDown":
      return (at + 1) % count;
    case "ArrowUp":
      return at <= 0 ? count - 1 : at - 1;
    case "Home":
      return 0;
    case "End":
      return count - 1;
    default:
      return null;
  }
}
