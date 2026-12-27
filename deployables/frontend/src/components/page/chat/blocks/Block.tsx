import type { View } from "@/bindings";
import Directions from "./Directions";
import DraftCard from "./DraftCard";
import { MailCards, MailLinks } from "./Mails";
import Proposal from "./Proposal";
import SendPreview from "./SendPreview";

/** What a call has to show, besides the line that says what it did */
export default function Block({
  seq,
  callId,
  view,
}: {
  /** of the message */
  seq: number;
  callId: string;
  view: View;
}) {
  switch (view.type) {
    case "Listed":
      return null;
    case "Read":
    case "MarkRead":
      return <MailLinks numbers={view.mails} />;
    case "Mails":
      return <MailCards cards={view.cards} />;
    case "Directions":
      return <Directions directions={view.directions} />;
    case "Draft":
      return <DraftCard accountId={view.account_id} draftId={view.draft_id} />;
    case "Proposal":
      return <Proposal seq={seq} callId={callId} view={view} />;
    case "Send":
      return <SendPreview from={view.from} fields={view.fields} />;
    default: {
      const exhaustive: never = view;
      return exhaustive;
    }
  }
}
