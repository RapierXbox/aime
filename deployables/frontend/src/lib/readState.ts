import { commands } from "@/bindings";

export const MARK_READ_DELAY_MS = 3000;

// only one message is open at a time, so one slot is enough
let pending: { msgId: string; timer: number } | null = null;

export async function setRead(accountId: string, msgId: string, read: boolean) {
  // a manual choice wins over the timer of the open message
  if (pending?.msgId === msgId) clearTimeout(pending.timer);
  const res = await commands.setMessageRead(accountId, msgId, read);
  if (res.status === "error") throw res.error;
}

/** Marks the message as read once it stayed open long enough. Returns the cancel function. */
export function markReadAfterDelay(accountId: string, msgId: string) {
  const timer = window.setTimeout(() => {
    // nobody asked for this, so no error UI: the message just stays unread
    setRead(accountId, msgId, true).catch(console.warn);
  }, MARK_READ_DELAY_MS);
  pending = { msgId, timer };
  return () => clearTimeout(timer);
}
