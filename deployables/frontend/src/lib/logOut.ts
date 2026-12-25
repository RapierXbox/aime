import { create } from "zustand";
import { commands, type BackupStatus } from "@/bindings";
import { useAuthStore } from "./AuthStore";
import { unwrap } from "./drafts";

export type LogOutScope = "device" | "everywhere";

/** What a logout would leave on this computer, set while the dialog asks about it */
export type LogOutQuestion = {
  scope: LogOutScope;
  hasKey: boolean;
  copies: number;
  busy: boolean;
};

export const useLogOutStore = create<{ question: LogOutQuestion | null }>()(
  () => ({ question: null }),
);

export function logOut(scope: LogOutScope) {
  const store = useAuthStore.getState();
  return scope === "everywhere" ? store.logOutEverywhere() : store.logOut();
}

/** Logs out right away if there is nothing to ask about */
export async function requestLogOut(scope: LogOutScope) {
  let status: BackupStatus;
  try {
    status = await unwrap(commands.backupStatus());
  } catch {
    // a keyring that cannot be read must not keep anybody logged in
    return logOut(scope);
  }
  const { enabled, copies, activity } = status;
  if (!enabled && copies.length === 0) return logOut(scope);
  useLogOutStore.setState({
    question: {
      scope,
      hasKey: enabled,
      copies: copies.length,
      busy: activity.kind === "Running",
    },
  });
}
