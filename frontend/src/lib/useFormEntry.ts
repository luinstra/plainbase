import { useState } from "react";

/** Preserve admitted forms so background refreshes cannot discard a draft. */
export function useFormEntry(key: string | null, allowed: boolean | null): boolean | null {
  const [admittedKey, setAdmittedKey] = useState<string | null>(null);
  if (key !== null && admittedKey === key) return true;
  const nextKey = allowed === true ? key : null;
  if (admittedKey !== nextKey) setAdmittedKey(nextKey);
  return allowed;
}
