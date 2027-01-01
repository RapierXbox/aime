import { PenLine } from "lucide-react";
import type { DraftStatus } from "@/bindings";
import { cleanSubject, displayName } from "@/lib/mailFormat";
import { useNavigationStore } from "@/lib/NavigationStore";
import { cn } from "@/lib/utils";
import { useChatView } from "./context";
import { errorMessage } from "./useAction";
import { useDraft } from "./useDraft";

const STATUS: Record<DraftStatus, string> = {
  Local: "Not sent",
  Synced: "Not sent, saved to Gmail",
  Conflict: "Changed in Gmail",
  Missing: "Missing in Gmail",
  Unsupported: "Can only be edited in Gmail",
  Sending: "Sending",
  Unknown: "Gmail status unknown",
  Sent: "Sent",
  Deleted: "Discarded",
};

const recipientOf = (to: string) =>
  (to.includes(",") ? to : displayName(to)).trim() || "nobody yet";

/** Always shows the draft as it is now, not as it was written */
export default function DraftCard({
  accountId,
  draftId,
}: {
  accountId: string;
  draftId: string;
}) {
  const { draft, fields, gone, error } = useDraft(accountId, draftId);
  const { openDraft } = useChatView();
  // behind a chat that takes the whole window it can't be seen
  const isOpen = useNavigationStore(
    ({ chatFull, rightPanel }) =>
      !chatFull &&
      rightPanel?.view === "draft" &&
      rightPanel.draftId === draftId,
  );
  const layout =
    "flex w-full items-center gap-2.5 border border-border px-3 py-2.5 text-left text-xs";
  const icon = <PenLine aria-hidden className="size-4 shrink-0 text-ai" />;

  if (gone)
    return (
      <div className={cn(layout, "text-muted-foreground")}>
        {icon}
        Discarded draft
        {fields && ` to ${recipientOf(fields.to)}`}
      </div>
    );
  if (error)
    return (
      <p role="alert" className={cn(layout, "text-destructive")}>
        {errorMessage(error)}
      </p>
    );
  if (!draft || !fields)
    return (
      <div className={cn(layout, "text-muted-foreground")}>
        {icon}Loading the draft
      </div>
    );

  const sent = draft.status === "Sent";
  const content = (
    <>
      {icon}
      <span className="min-w-0 flex-1">
        <span className="block truncate text-sm font-semibold">
          {sent ? "Sent to " : "Draft to "}
          {recipientOf(fields.to)}
        </span>
        <span className="block truncate">
          {cleanSubject(fields.subject) || "(No subject)"}
        </span>
        <span className="line-clamp-2 text-muted-foreground">
          {fields.body_text.trim()}
        </span>
        {!sent && (
          <span className="mt-1 block text-muted-foreground">
            {STATUS[draft.status]}
          </span>
        )}
      </span>
    </>
  );
  if (sent) return <div className={layout}>{content}</div>;
  if (isOpen)
    return (
      <div className={layout}>
        {content}
        <span className="shrink-0 text-muted-foreground">Already open</span>
      </div>
    );
  return (
    <button
      type="button"
      className={cn(
        layout,
        "cursor-pointer hover:bg-ai-soft focus-visible:outline-2 focus-visible:outline-ai-dot",
      )}
      onClick={() => openDraft(accountId, draftId)}
    >
      {content}
      <span className="shrink-0 font-medium text-ai">Open</span>
    </button>
  );
}
