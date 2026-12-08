import { useState } from "react";

/** Resolve the gate once per form entry so background refreshes cannot discard a draft. */
export function useFormEntry(key: string | null, allowed: boolean | null): boolean | null {
  const [entry, setEntry] = useState({ key, allowed });
  if (entry.key !== key || (entry.allowed === null && allowed !== null)) {
    setEntry({ key, allowed });
    return allowed;
  }
  return entry.allowed;
}
