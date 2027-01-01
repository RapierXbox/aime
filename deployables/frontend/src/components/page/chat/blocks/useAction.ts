import { useState } from "react";
import { emailError } from "@/lib/drafts";
import { aiErrorMessage } from "@/lib/models";

/** Drafts are saved before a chat goes on, so both kinds of errors come up */
export const errorMessage = (error: unknown) =>
  typeof error === "object" && error !== null && "kind" in error
    ? aiErrorMessage(error)
    : emailError(error);

/** A mail that is gone is an object, a draft that could not be saved before is a string */
export const openMailError = (error: unknown) =>
  typeof error === "string"
    ? errorMessage(error)
    : "Could not open this mail. It may not exist anymore.";

export function useAction() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const run = async (work: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await work();
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  return { busy, error, run };
}
