import type { MailCard } from "@/bindings";
import { useChatView } from "./context";
import { dateOf, senderOf, subjectOf } from "./mailText";

/** Mails as an answer, with why each one is in the list */
export function MailCards({ cards }: { cards: MailCard[] }) {
  const { mails, openMail } = useChatView();
  return (
    <ul className="divide-y divide-border border border-border text-xs">
      {cards.map(({ n, note }) => {
        const mail = mails[n];
        return (
          mail && (
            <li key={n}>
              <button
                type="button"
                className="block w-full cursor-pointer px-3 py-2 text-left hover:bg-muted focus-visible:outline-2 focus-visible:outline-ai-dot"
                onClick={() => openMail(mail)}
              >
                <span className="flex items-baseline gap-2">
                  <span className="min-w-0 truncate text-sm font-semibold">
                    {senderOf(mail)}
                  </span>
                  <span className="ml-auto shrink-0 text-muted-foreground tabular-nums">
                    {dateOf(mail)}
                  </span>
                </span>
                <span className="block truncate">{subjectOf(mail)}</span>
                {note && (
                  <span className="block text-muted-foreground">{note}</span>
                )}
              </button>
            </li>
          )
        );
      })}
    </ul>
  );
}

/** Mails that something was done with */
export function MailLinks({ numbers }: { numbers: number[] }) {
  const { mails, openMail } = useChatView();
  return (
    <ul className="space-y-1 text-xs">
      {numbers.map((n) => {
        const mail = mails[n];
        return (
          mail && (
            <li key={n} className="flex min-w-0 items-baseline gap-2">
              <button
                type="button"
                className="min-w-0 cursor-pointer truncate text-left text-foreground underline decoration-border underline-offset-3 hover:decoration-current focus-visible:outline-2 focus-visible:outline-ai-dot"
                onClick={() => openMail(mail)}
              >
                {subjectOf(mail)}
              </button>
              <span className="shrink-0 text-muted-foreground">
                {senderOf(mail)}
              </span>
            </li>
          )
        );
      })}
    </ul>
  );
}
