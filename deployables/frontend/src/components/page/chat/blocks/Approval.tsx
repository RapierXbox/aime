import { commands, type ToolCall } from "@/bindings";
import { Button } from "@/components/ui/button";
import {
  Item,
  ItemActions,
  ItemContent,
  ItemFooter,
  ItemTitle,
} from "@/components/ui/item";
import { withoutYes } from "@/lib/composer";
import { flushAllDrafts } from "@/lib/DraftStore";
import { unwrap } from "@/lib/drafts";
import Block from "./Block";
import { useChatView } from "./context";
import { useAction } from "./useAction";

function questionOf({ name, view }: ToolCall) {
  switch (view?.type) {
    case "Send":
      return { title: "Send this mail?", action: "Send" };
    case "MarkRead": {
      const as = view.read ? "read" : "unread";
      const mails =
        view.mails.length === 1 ? "this mail" : `${view.mails.length} mails`;
      return { title: `Mark ${mails} as ${as}?`, action: `Mark as ${as}` };
    }
    default:
      return { title: `Allow ${name}?`, action: "Allow" };
  }
}

/** A call that waits for the user. Nothing here has the focus or a shortcut, a yes is a click on it. */
export default function Approval({
  seq,
  call,
  reason,
}: {
  /** of the message */
  seq: number;
  call: ToolCall;
  reason: string | null;
}) {
  const { chatId, working } = useChatView();
  const { busy, error, run } = useAction();
  const { title, action } = questionOf(call);
  const answer = (approved: boolean) =>
    void run(async () => {
      // the draft can be open and not saved yet, what was agreed to does not count then
      if (approved) await flushAllDrafts();
      await unwrap(commands.answerApproval(chatId, call.id, approved));
      // it goes on where it was, and can read more there
      withoutYes(chatId);
    });
  return (
    <Item variant="outline" role="group" aria-label={title}>
      <ItemContent className="min-w-0 basis-full gap-2.5">
        <ItemTitle>{title}</ItemTitle>
        {call.view && <Block seq={seq} callId={call.id} view={call.view} />}
        {reason && <p className="text-xs text-muted-foreground">{reason}</p>}
        {error && (
          <p role="alert" className="text-xs text-destructive">
            {error}
          </p>
        )}
      </ItemContent>
      <ItemFooter className="justify-end">
        <ItemActions>
          <Button
            variant="outline"
            size="sm"
            className="rounded-none"
            disabled={busy || working}
            onClick={() => answer(false)}
          >
            Deny
          </Button>
          <Button
            size="sm"
            className="rounded-none bg-ai text-ai-foreground hover:bg-ai/90"
            disabled={busy || working}
            onClick={() => answer(true)}
          >
            {action}
          </Button>
        </ItemActions>
      </ItemFooter>
    </Item>
  );
}
