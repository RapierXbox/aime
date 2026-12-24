import { create } from "zustand";
import { Channel } from "@tauri-apps/api/core";
import { syncDraftAccount } from "./DraftStore";
import {
  commands,
  type AppError,
  type GmailApiError,
  type Progress,
} from "@/bindings";

// TODO: rename to TaskStore for all asynchronous global tasks

type AccountSyncState = {
  status: "idle" | "syncing" | "ok" | "error";
  progress: number | null;
  statusMessage: string | null;
};

const idleState: AccountSyncState = {
  status: "idle",
  progress: null,
  statusMessage: null,
};

const unknownSyncError = "Sync failed unexpectedly. See the log for details.";

const gmailErrorMessages: Partial<Record<GmailApiError & string, string>> = {
  HttpError: "Cannot reach Gmail. Check your internet connection.",
  RateLimited: "Gmail rate limit reached. Wait a minute, then sync again.",
  DailyLimitExceeded: "Gmail daily quota used up. Try again tomorrow.",
  MissingToken: "Gmail access expired. Reconnect this account in Settings.",
};

function gmailStatusMessage(status: number): string {
  if (status === 401 || status === 403)
    return "Gmail denied access. Reconnect this account in Settings.";
  if (status >= 500)
    return `Gmail is having problems (HTTP ${status}). Try again later.`;
  return `Gmail rejected the request (HTTP ${status}).`;
}

export function syncErrorMessage(error: AppError): string {
  if (typeof error === "string" || error.GmailApiErr === undefined)
    return unknownSyncError;

  const gmailError = error.GmailApiErr;
  if (typeof gmailError === "string")
    return gmailErrorMessages[gmailError] ?? unknownSyncError;
  if (gmailError.Failure !== undefined)
    return gmailStatusMessage(gmailError.Failure);
  return unknownSyncError;
}

type MailSyncResult = Awaited<ReturnType<typeof commands.emailSync>>;

/** null if the mailbox synced */
function formatMailSyncError(
  result: PromiseSettledResult<MailSyncResult>,
): string | null {
  if (result.status === "rejected") return unknownSyncError;
  if (result.value.status === "error")
    return syncErrorMessage(result.value.error);
  return null;
}

type SyncStore = {
  byAccount: Record<string, AccountSyncState>;
  sync: (accountId: string, full?: boolean) => void;
};

export const useSyncStore = create<SyncStore>()((set, get) => ({
  byAccount: {},

  sync: (accountId, full = false) => {
    const set_ = (patch: Partial<AccountSyncState>) =>
      set((s) => ({
        byAccount: {
          ...s.byAccount,
          [accountId]: { ...(s.byAccount[accountId] ?? idleState), ...patch },
        },
      }));

    if (get().byAccount[accountId]?.status === "syncing") return;

    const chan = new Channel<Progress>();
    chan.onmessage = (p) => {
      if (p.Update) {
        set_({ progress: p.Update.completed / p.Update.out_of });
      } else if (p.Message) {
        set_({ statusMessage: p.Message });
      }
    };

    set_({ status: "syncing", progress: null, statusMessage: null });

    const req = full
      // forcing a full sync is meant for dev only
      ? commands.devEmailFullSync(accountId, chan)
      : commands.emailSync(accountId, chan);

    void Promise.allSettled([req, syncDraftAccount(accountId)]).then(
      ([mail, drafts]) => {
        const mailError = formatMailSyncError(mail);
        const draftsOk = drafts.status === "fulfilled";
        const ok = mailError === null && draftsOk;

        const mailText = mailError ?? "synced";
        const draftsText = draftsOk ? "synced" : "failed";
        set_({
          status: ok ? "ok" : "error",
          // todo: use real toast notifs
          statusMessage: `Mailbox: ${mailText} Drafts: ${draftsText}`,
          progress: 1,
        });

        // errors stay visible until the next sync
        if (ok)
          setTimeout(() => {
            // the next sync may already be running
            if (get().byAccount[accountId]?.status === "ok")
              set_({ status: "idle", progress: null });
          }, 5000);
      },
    );
  },
}));

export const accountSyncState = (
  state: SyncStore,
  accountId: string,
): AccountSyncState => state.byAccount[accountId] ?? idleState;
