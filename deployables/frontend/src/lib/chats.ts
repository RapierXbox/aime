import { create } from "zustand";
import {
  commands,
  events,
  type ChatEvent,
  type ChatMessage,
  type ChatSummary,
  type MailRef,
} from "@/bindings";
import { unwrap } from "./drafts";

/** What is said in a chat. Only kept for chats that were opened. */
export type ChatContent = {
  messages: ChatMessage[];
  /** by their number in the chat, what the text cites as [m<n>] */
  mails: Record<number, MailRef>;
  loaded: boolean;
};

type ChatStore = {
  /** newest first, null until they are loaded */
  chats: ChatSummary[] | null;
  contents: Record<string, ChatContent>;
};

const EMPTY: ChatContent = { messages: [], mails: {}, loaded: false };

export const useChatStore = create<ChatStore>()(() => ({
  chats: null,
  contents: {},
}));

/** The step can have been done again since, then `rev` starts over */
const isNewer = (a: ChatMessage, b: ChatMessage) =>
  a.created_at === b.created_at ? a.rev >= b.rev : a.created_at > b.created_at;

function withMessage(messages: ChatMessage[], message: ChatMessage) {
  const at = messages.findIndex((it) => it.seq >= message.seq);
  if (at === -1) return [...messages, message];
  if (messages[at].seq !== message.seq)
    return messages.toSpliced(at, 0, message);
  return isNewer(message, messages[at]) ? messages.with(at, message) : messages;
}

const withMails = (mails: ChatContent["mails"], added: MailRef[]) => ({
  ...mails,
  ...Object.fromEntries(added.map((it) => [it.n, it])),
});

const withSummary = (chats: ChatSummary[], chat: ChatSummary) =>
  [chat, ...chats.filter((it) => it.id !== chat.id)].sort(
    (a, b) => b.updated_at - a.updated_at,
  );

const without = <T>(record: Record<string, T>, key: string) =>
  Object.fromEntries(Object.entries(record).filter(([it]) => it !== key));

export function applyChatEvent(state: ChatStore, event: ChatEvent): ChatStore {
  switch (event.type) {
    case "Changed":
      return { ...state, chats: withSummary(state.chats ?? [], event.chat) };
    case "Deleted":
      return {
        chats: (state.chats ?? []).filter((it) => it.id !== event.chat_id),
        contents: without(state.contents, event.chat_id),
      };
    case "Message":
    case "Mails": {
      const content = state.contents[event.chat_id];
      // not opened yet, it is loaded as a whole then
      if (!content) return state;
      const changed =
        event.type === "Mails"
          ? { ...content, mails: withMails(content.mails, event.mails) }
          : {
              ...content,
              messages: withMessage(content.messages, event.message),
            };
      return {
        ...state,
        contents: { ...state.contents, [event.chat_id]: changed },
      };
    }
  }
}

/** Listens before it loads, so nothing falls in between */
export function subscribeChats(): () => void {
  let stopped = false;
  const listening = events.chatEvent.listen(({ payload }) => {
    if (!stopped) useChatStore.setState((it) => applyChatEvent(it, payload));
  });
  void listening
    .then(() => unwrap(commands.listChats()))
    .then((loaded) => {
      if (stopped) return;
      useChatStore.setState(({ chats }) => ({
        // what came as an event in the meantime is newer
        chats: (chats ?? []).reduce(withSummary, loaded),
      }));
    })
    .catch(() =>
      useChatStore.setState(({ chats }) => ({ chats: chats ?? [] })),
    );
  return () => {
    stopped = true;
    void listening.then((unlisten) => unlisten());
  };
}

export async function loadChat(id: string) {
  if (useChatStore.getState().contents[id]?.loaded) return;
  // from here on events are kept
  useChatStore.setState(({ contents }) => ({
    contents: { ...contents, [id]: contents[id] ?? EMPTY },
  }));
  const chat = await unwrap(commands.getChat(id));
  useChatStore.setState(({ contents }) => {
    const content = contents[id] ?? EMPTY;
    return {
      contents: {
        ...contents,
        [id]: {
          messages: chat.messages.reduce(withMessage, content.messages),
          mails: { ...withMails({}, chat.mails), ...content.mails },
          loaded: true,
        },
      },
    };
  });
}

export const keyOf = (accountId: string, messageId: string | null) =>
  `${accountId}:${messageId}`;

const indexes = new WeakMap<ChatSummary[], Map<string, ChatSummary[]>>();

/**
 * Chats in which a mail was mentioned or read, newest first. Every row of a list asks, so the chats are
 * looked through once per change and not per row.
 */
export function chatsByMail(chats: ChatSummary[]) {
  const known = indexes.get(chats);
  if (known) return known;
  const index = new Map<string, ChatSummary[]>();
  for (const chat of chats)
    for (const mail of chat.mails) {
      const key = keyOf(mail.account_id, mail.message_id);
      index.set(key, [...(index.get(key) ?? []), chat]);
    }
  indexes.set(chats, index);
  return index;
}
