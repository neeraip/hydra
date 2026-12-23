import { useEffect } from "react";

/** Calls `onFocus` each time the app's window becomes the active one. */
export function useWindowFocus(onFocus: () => void): void {
  useEffect(() => {
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [onFocus]);
}
