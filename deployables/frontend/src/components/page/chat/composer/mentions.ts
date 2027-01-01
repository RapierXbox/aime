import type { InfiniteData, QueryClient } from "@tanstack/react-query";
import type { ListMessages, MailRef, Message } from "@/bindings";
import { useChatStore } from "@/lib/chats";
import { mentionOf, type Mention } from "@/lib/composer";
import { sentDate } from "@/lib/mailFormat";
import { useNavigationStore } from "@/lib/NavigationStore";
import { senderOf, subjectOf } from "../blocks/mailText";
import { sameMail } from "./content";

export type FoundMail = Mention & { date: number };

/** Of an entry in the menu, the message box points at the active one */
export const optionId = (menuId: string, index: number) => `${menuId}-${index}`;

const MAX_FOUND = 8;

/** What is typed after an @ that starts a word, null if there is none */
export const mentionQuery = (before: string): string | null =>
  before.match(/(?:^|\s)@((?:[^\s@][^@]*)?)$/)?.[1] ?? null;

const ofMessage = (accountId: string, message: Message): FoundMail => ({
  ...mentionOf(accountId, message),
  date: sentDate(message.date_header, message.internal_date)?.getTime() ?? 0,
});

const ofRef = (mail: MailRef): FoundMail => ({
  account_id: mail.account_id,
  message_id: mail.message_id,
  subject: subjectOf(mail),
  from: senderOf(mail),
  date: mail.date ?? 0,
});

/** Every mail the app has at hand: loaded lists, the open one, those of the chat */
export function knownMails(
  client: QueryClient,
  chatId: string | null,
): FoundMail[] {
  const listed = client
    .getQueriesData<InfiniteData<ListMessages>>({ queryKey: ["inbox"] })
    .flatMap(([key, data]) =>
      (data?.pages ?? []).flatMap((page) =>
        page.messages.map((it) => ofMessage(String(key[1]), it)),
      ),
    );
  const panel = useNavigationStore.getState().rightPanel;
  const open =
    panel?.view === "email" ? [ofMessage(panel.accountId, panel.message)] : [];
  const mails = chatId
    ? Object.values(useChatStore.getState().contents[chatId]?.mails ?? {})
    : [];
  const byId = new Map(
    [...mails.map(ofRef), ...listed, ...open]
      .filter((it) => it.message_id)
      .map((it) => [`${it.account_id} ${it.message_id}`, it]),
  );
  return [...byId.values()].sort((a, b) => b.date - a.date);
}

export function matchMails(
  mails: FoundMail[],
  query: string,
  mentioned: Mention[],
): FoundMail[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  return mails
    .filter((mail) => {
      const text = `${mail.subject} ${mail.from}`.toLowerCase();
      return (
        words.every((it) => text.includes(it)) &&
        !mentioned.some((it) => sameMail(it, mail))
      );
    })
    .slice(0, MAX_FOUND);
}
