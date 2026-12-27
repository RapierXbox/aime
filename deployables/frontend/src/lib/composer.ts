import type { Value } from "platejs";
import { create } from "zustand";
import { useShallow } from "zustand/react/shallow";
import {
  commands,
  type Message,
  type ModelChoice,
  type ModelStop,
  type NewPart,
  type PermissionMode,
} from "@/bindings";
import { loadChat, useChatStore } from "./chats";
import { flushAllDrafts } from "./DraftStore";
import { unwrap } from "./drafts";
import { cleanSubject, displayName } from "./mailFormat";
import { choiceOf, useAiSettings, useProviders } from "./models";
import { useNavigationStore } from "./NavigationStore";

/** A mail as a chip in the message box */
export type Mention = {
  account_id: string;
  message_id: string;
  subject: string;
  from: string;
};

/** Key of the chat that has no id yet */
export const NEW = "new";

/** What was not sent yet and why, by chat */
export const unsent = new Map<string, { value: Value; error: string | null }>();

type ComposerStore = {
  /** mails that were picked somewhere else, the message box takes them in */
  waiting: Mention[];
  /** the model the user chose, by chat */
  picked: Record<string, ModelStop>;
  /** what a new chat may do */
  newMode: PermissionMode;
  /** by chat the provider that may get all of it, although another one was used before */
  shared: Record<string, string>;
  /** by chat, if its message box sends right now and how often it did */
  sends: Record<string, { busy: boolean; count: number }>;
};

export const useComposerStore = create<ComposerStore>()(() => ({
  waiting: [],
  picked: {},
  newMode: "Ask",
  shared: {},
  sends: {},
}));

export const mentionOf = (accountId: string, message: Message): Mention => ({
  account_id: accountId,
  message_id: message.provider_msg_id ?? "",
  subject: cleanSubject(message.subject ?? "") || "(No subject)",
  from: displayName(message.from_addr ?? ""),
});

/** Puts a mail into the message box, and opens a new chat if there is none */
export function mentionMail(mention: Mention) {
  if (!useNavigationStore.getState().chat)
    useNavigationStore.getState().newChat();
  useComposerStore.setState(({ waiting }) => ({
    waiting: [...waiting, mention],
  }));
}

export function takeMentions(): Mention[] {
  const { waiting } = useComposerStore.getState();
  if (waiting.length > 0) useComposerStore.setState({ waiting: [] });
  return waiting;
}

const sameModel = (stop: ModelStop, choice: ModelChoice) =>
  stop.provider === choice.provider &&
  stop.model === choice.model &&
  stop.effort === choice.effort;

/** What the next message of the open chat runs on: picked, else the last one, else the start */
export function useCurrentStop(): ModelStop | null {
  const chat = useNavigationStore((it) => it.chat?.id ?? NEW);
  const picked = useComposerStore((it) => it.picked[chat]);
  // every piece of an answer is a new message, but the model stays the same
  const last = useChatStore(
    useShallow(
      (it) => it.contents[chat]?.messages.findLast((it) => it.model)?.model,
    ),
  );
  const settings = useAiSettings().data;
  if (picked) return picked;
  if (last)
    return (
      settings?.stops.find((it) => sameModel(it, last)) ?? {
        ...last,
        name: last.model,
        color: "var(--ai-dot)",
      }
    );
  return settings?.stops[settings.start] ?? null;
}

const mayShare = (chat: string, stop: ModelStop) =>
  useComposerStore.getState().shared[chat] === stop.provider;

export function share(chat: string, stop: ModelStop) {
  useComposerStore.setState(({ shared }) => ({
    shared: { ...shared, [chat]: stop.provider },
  }));
}

/** The yes was for one run. The chat can read more elsewhere before it comes back. */
export const withoutYes = (chat: string) =>
  useComposerStore.setState(({ shared }) => {
    const rest = { ...shared };
    delete rest[chat];
    return { shared: rest };
  });

/**
 * The provider that worked on the chat before, if the user has to agree first that the next one gets
 * everything in it. The backend insists on that.
 */
export function useSharedFrom(chat: string | null): string | null {
  const stop = useCurrentStop();
  const providers = useProviders().data;
  const agreed = useComposerStore((it) => (chat ? it.shared[chat] : null));
  const last = useChatStore((it) =>
    chat
      ? it.contents[chat]?.messages.findLast((it) => it.model)?.model?.provider
      : null,
  );
  if (!stop || !last || last === stop.provider || agreed === stop.provider)
    return null;
  // mail that stays on this device is not shared with anybody
  const next = providers?.find((it) => it.id === stop.provider);
  return next && !next.local ? last : null;
}

export function pickModel(stop: ModelStop) {
  const chat = useNavigationStore.getState().chat?.id ?? NEW;
  useComposerStore.setState(({ picked }) => ({
    picked: { ...picked, [chat]: stop },
  }));
}

/** Sends to the open chat or starts it. Throws an AiError. */
export async function sendMessage(parts: NewPart[], stop: ModelStop) {
  const id = useNavigationStore.getState().chat?.id ?? null;
  const summary = useChatStore.getState().chats?.find((it) => it.id === id);
  const mode = summary?.mode ?? useComposerStore.getState().newMode;
  // the model reads drafts as they are saved
  await flushAllDrafts();
  const chat = await unwrap(
    commands.sendChatMessage(
      id,
      parts,
      choiceOf(stop),
      mode,
      id !== null && mayShare(id, stop),
    ),
  );
  if (id !== null) return withoutYes(id);
  // what was typed next to a starter goes along
  const typed = unsent.get(NEW);
  if (typed && !useComposerStore.getState().sends[NEW]?.busy)
    unsent.set(chat.id, typed);
  unsent.delete(NEW);
  useComposerStore.setState(({ picked }) => {
    const { [NEW]: moved, ...rest } = picked;
    return { picked: moved ? { ...rest, [chat.id]: moved } : rest };
  });
  void loadChat(chat.id);
  useNavigationStore.getState().chatStarted(chat.id);
}

/** Goes on after a problem */
export async function continueChat(chat: string, stop: ModelStop) {
  await unwrap(
    commands.continueChat(chat, choiceOf(stop), mayShare(chat, stop)),
  );
  withoutYes(chat);
}
