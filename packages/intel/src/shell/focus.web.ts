export function hasBrowserFocus(control: unknown): boolean {
  return typeof document !== "undefined" && document.activeElement === control;
}
