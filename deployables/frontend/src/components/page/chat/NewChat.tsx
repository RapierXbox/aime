import {
  Inbox,
  ListTodo,
  MailQuestionMark,
  PenLine,
  SquarePen,
  TextInitial,
  type LucideIcon,
} from "lucide-react";
import type { Message } from "@/bindings";
import { sendMessage, useCurrentStop } from "@/lib/composer";
import { aiErrorMessage, useAiSettings } from "@/lib/models";
import { useNavigationStore } from "@/lib/NavigationStore";
import { useAction } from "./blocks/useAction";

type Starter = { icon: LucideIcon; text: string };

const MAIL_STARTERS: Starter[] = [
  { icon: TextInitial, text: "Summarise this mail" },
  { icon: PenLine, text: "Draft a reply" },
  { icon: ListTodo, text: "What does this need from me?" },
];

const STARTERS: Starter[] = [
  { icon: Inbox, text: "What is new in my inbox?" },
  { icon: MailQuestionMark, text: "Which unread mails need an answer?" },
  { icon: SquarePen, text: "Write a mail" },
];

/** What a chat shows before its first message. A starter is sent right away. */
export default function NewChat({
  mail,
}: {
  /** the mail that is open beside the chat */
  mail: { accountId: string; message: Message } | null;
}) {
  const stop = useCurrentStop();
  const settings = useAiSettings();
  const openSettings = useNavigationStore((it) => it.openSettings);
  const { busy, error, run } = useAction();

  const messageId = mail?.message.provider_msg_id ?? null;
  const about =
    mail && messageId !== null
      ? { account_id: mail.accountId, message_id: messageId }
      : null;

  const start = (text: string) => {
    if (!stop) return openSettings("models");
    const mails = about ? [{ type: "Mail" as const, ...about }] : [];
    void run(() => sendMessage([{ type: "Text", text }, ...mails], stop));
  };

  const problem = error ?? (settings.error && aiErrorMessage(settings.error));
  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
      <div className="m-auto w-full max-w-[460px] px-4 py-8">
        <h3 className="font-heading text-xl">
          {about ? "Ask about this mail" : "Ask about your mail"}
        </h3>
        <p className="mt-1 text-sm text-muted-foreground">
          {settings.isSuccess && !stop
            ? "There is no model yet. Set one up in Settings first."
            : "AiMe can read your mail and write drafts. It never sends one without asking you."}
        </p>
        <ul className="mt-5 divide-y divide-border border border-border">
          {(about ? MAIL_STARTERS : STARTERS).map(({ icon: Icon, text }) => (
            <li key={text}>
              <button
                type="button"
                disabled={busy || settings.isPending}
                className="flex w-full cursor-pointer items-center gap-2.5 px-3 py-2.5 text-left text-sm outline-none hover:bg-ai-soft focus-visible:ring-1 focus-visible:ring-ring focus-visible:ring-inset disabled:cursor-default disabled:opacity-50"
                onClick={() => start(text)}
              >
                <Icon aria-hidden className="size-4 shrink-0 text-ai" />
                {text}
              </button>
            </li>
          ))}
        </ul>
        {problem && (
          <p role="alert" className="mt-3 text-sm text-destructive">
            {problem}
          </p>
        )}
      </div>
    </div>
  );
}
