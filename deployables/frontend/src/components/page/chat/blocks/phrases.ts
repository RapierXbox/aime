import {
  Compass,
  Inbox,
  List,
  MailCheck,
  MailOpen,
  PenLine,
  Send,
  Wrench,
  type LucideIcon,
} from "lucide-react";
import type { ToolCall } from "@/bindings";
import { cleanSubject } from "@/lib/mailFormat";

/** What a call says about itself, while it runs and after */
type Phrase = { icon: LucideIcon; doing: string; done: string };

/** Only complete once the model is done writing it, and it can be anything until it was checked */
function inputOf(call: ToolCall): Record<string, unknown> {
  try {
    const input: unknown = JSON.parse(call.input);
    return typeof input === "object" && input !== null ? { ...input } : {};
  } catch {
    return {};
  }
}

const counted = (n: number | null) =>
  n === null ? "mails" : n === 1 ? "1 mail" : `${n} mails`;

const MAILBOXES: Record<string, string> = {
  inbox: "the inbox",
  sent: "sent mail",
  starred: "starred mail",
  trash: "the trash",
  spam: "spam",
};
const mailboxName = (mailbox: unknown) =>
  MAILBOXES[String(mailbox).toLowerCase()] ?? "a mailbox";

export function phraseOf(call: ToolCall): Phrase {
  const { name, view, state } = call;
  const input = inputOf(call);
  const mails = counted(
    view?.type === "Read" || view?.type === "MarkRead"
      ? view.mails.length
      : Array.isArray(input.mails)
        ? input.mails.length
        : null,
  );
  switch (name) {
    case "list_mail": {
      const listed = view?.type === "Listed" ? view : null;
      const mailbox = mailboxName(listed?.mailbox ?? input.mailbox);
      return {
        icon: Inbox,
        doing: `Listing ${mailbox}`,
        done: `Listed ${counted(listed?.count ?? null)} in ${mailbox}`,
      };
    }
    case "read_mail":
      return {
        icon: MailOpen,
        doing: `Reading ${mails}`,
        done: `Read ${mails}`,
      };
    case "show_mails":
      return { icon: List, doing: "Picking mails", done: "Showed mails" };
    case "suggest_directions":
      return {
        icon: Compass,
        doing: "Looking for ways to go on",
        done: "Suggested ways to go on",
      };
    case "read_draft":
      return {
        icon: PenLine,
        doing: "Reading the draft",
        done: "Read the draft",
      };
    case "create_draft":
      return { icon: PenLine, doing: "Writing a draft", done: "Wrote a draft" };
    case "edit_draft":
      return {
        icon: PenLine,
        doing: "Changing the draft",
        done: "Changed the draft",
      };
    case "mark_read": {
      const read = view?.type === "MarkRead" ? view.read : input.read;
      const as = read === false ? "unread" : "read";
      return {
        icon: MailCheck,
        doing: `Marking ${mails} as ${as}`,
        done: `Marked ${mails} as ${as}`,
      };
    }
    case "send_draft": {
      const mail =
        view?.type === "Send"
          ? `“${cleanSubject(view.fields.subject) || "(No subject)"}” to ${cleanSubject(view.fields.to || view.fields.cc || view.fields.bcc)}`
          : "the mail";
      // nothing is on its way before the user agreed
      const asking = state.type === "Writing" || state.type === "Pending";
      return {
        icon: Send,
        doing: asking ? "Getting the mail ready to send" : `Sending ${mail}`,
        done: `Sent ${mail}`,
      };
    }
    default:
      return { icon: Wrench, doing: `Using ${name}`, done: `Used ${name}` };
  }
}
