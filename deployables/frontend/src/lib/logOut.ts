import { create } from "zustand";
import { commands, type BackupStatus } from "@/bindings";
import { useAuthStore } from "./AuthStore";
import { unwrap } from "./drafts";

export type LogOutScope = "device" | "everywhere";
/** The login is gone already, only what it left on this computer is asked about */
export type LogOutAfter = "deleted" | "removed";

/** What a logout would leave on this computer, set while the dialog asks about it */
export type LogOutQuestion = {
  scope: LogOutScope | LogOutAfter;
  hasKey: boolean;
  copies: number;
  /** a key of an older version of the app that no account has claimed, it always stays */
  oldKey: boolean;
  /** the status could not be read, so a key and copies may be there */
  unknown: boolean;
};

export const useLogOutStore = create<{ question: LogOutQuestion | null }>()(
  () => ({ question: null }),
);

export function logOut(scope: LogOutScope) {
  const store = useAuthStore.getState();
  return scope === "everywhere" ? store.logOutEverywhere() : store.logOut();
}

async function question(
  scope: LogOutQuestion["scope"],
): Promise<LogOutQuestion> {
  const nothing = { scope, hasKey: false, copies: 0, oldKey: false };
  let status: BackupStatus;
  try {
    status = await unwrap(commands.backupStatus());
  } catch {
    return { ...nothing, unknown: true };
  }
  const { enabled, unclaimed, copies } = status;
  return {
    scope,
    hasKey: enabled,
    copies: copies.length,
    oldKey: unclaimed,
    unknown: false,
  };
}

/** Logs out right away if there is nothing to ask or say */
export async function requestLogOut(scope: LogOutScope) {
  const asked = await question(scope);
  const { hasKey, copies, oldKey, unknown } = asked;
  if (!hasKey && !copies && !oldKey && !unknown) return logOut(scope);
  useLogOutStore.setState({ question: asked });
}

/** After the account was deleted or this device removed from it */
export async function askAfterLogOut(scope: LogOutAfter) {
  const asked = await question(scope);
  // an unclaimed key is not from this login for sure, and nothing is lost by leaving it
  if (!asked.hasKey && !asked.copies && !asked.unknown) return;
  useLogOutStore.setState({ question: asked });
}
