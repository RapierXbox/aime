import type { SettingsSection } from "@/components/page/Settings";
import { create } from "zustand";
import { persist } from "zustand/middleware";
import { commands, type ChatSummary, type MailBox, type Message, type ComposeMode } from "@/bindings";
import { flushAllDrafts, useDraftStore } from "./DraftStore";
import { unwrap } from "./drafts";

type NavigationStoreState = {
  inbox: { accountId: string; inboxId: MailBox } | null;
  // independent of inbox, so switching inbox keeps the panel open
  // ponytail: holds the Message itself, not persisted and not refreshed on invalidation.
  // switch to an id + get_message command once that exists
  rightPanel: { view: "email"; accountId: string; message: Message } | { view: "draft"; accountId: string; draftId: string } | null;
  // the open chat, its id is null until the first message is sent
  chat: { id: string | null } | null;
  // the chat takes the whole window although a mail or draft is open
  chatFull: boolean;
  // what the list pane shows
  list: "mail" | "chats";
  // what is searched for, empty before the first search, null while an inbox is shown
  search: string | null;
  // open settings section, null when the settings dialog is closed
  settings: SettingsSection | null;
};

type NavigationStoreActions = {
  openInbox: (accountId: string, inboxId: MailBox) => void;
  openSearch: (query: string) => void;
  selectEmail: (accountId: string, message: Message) => Promise<void>;
  selectDraft: (accountId: string, draftId: string) => Promise<void>;
  closePanel: () => Promise<void>;
  compose: (accountId: string, mode: ComposeMode, sourceId: string | null) => Promise<void>;
  openChat: (chat: ChatSummary) => Promise<void>;
  newChat: () => void;
  // the first message was sent, so the new chat has an id now
  chatStarted: (id: string) => void;
  closeChat: () => void;
  setChatFull: (full: boolean) => void;
  setList: (list: "mail" | "chats") => void;
  // opens a mail that a chat knows
  openMail: (accountId: string, messageId: string) => Promise<void>;
  openSettings: (section: SettingsSection) => void;
  closeSettings: () => void;
};

type NavigationStore = NavigationStoreState & NavigationStoreActions;

/// stores which inbox is open and whether the settings dialog is open
export const useNavigationStore = create<NavigationStore>()(
  persist(
    (set, get) => ({
      inbox: null,
      rightPanel: null,
      chat: null,
      chatFull: false,
      list: "mail",
      search: null,
      settings: null,

      openInbox: (accountId, inboxId) =>
        set({ inbox: { accountId, inboxId }, search: null, list: "mail" }),
      openSearch: (query) => set({ search: query, list: "mail" }),

      selectEmail: async (accountId, message) => { await flushAllDrafts(); set({ rightPanel: { view: "email", accountId, message }, chatFull: false }); },
      selectDraft: async (accountId, draftId) => { await flushAllDrafts(); set({ rightPanel: { view: "draft", accountId, draftId }, chatFull: false }); },
      closePanel: async () => { await flushAllDrafts(); set({ rightPanel: null }); },
      compose: async (accountId, mode, sourceId) => {
        await flushAllDrafts();
        const draft = await unwrap(commands.createDraft(accountId, mode, sourceId));
        useDraftStore.getState().adopt(draft);
        set({ rightPanel: { view: "draft", accountId, draftId: draft.id }, chatFull: false });
      },

      // a chat about one mail opens beside it, any other one needs the room for itself
      openChat: async ({ id, mails }) => {
        set({ chat: { id }, chatFull: mails.length !== 1 });
        if (mails.length === 1) await get().openMail(mails[0].account_id, mails[0].message_id);
      },
      newChat: () => set({ chat: { id: null }, chatFull: false }),
      chatStarted: (id) => set(({ chat }) => (chat?.id === null ? { chat: { id } } : {})),
      closeChat: () => set({ chat: null, chatFull: false }),
      setChatFull: (chatFull) => set({ chatFull }),
      setList: (list) => set({ list }),
      openMail: async (accountId, messageId) => {
        const message = await unwrap(commands.getMessage(accountId, messageId));
        await get().selectEmail(accountId, message);
      },

      openSettings: (section) => set({ settings: section }),
      closeSettings: () => set({ settings: null }),
    }),
    {
      name: "nav-storage",
      // settings dialog and search should not reopen after a restart
      partialize: (state) => ({ inbox: state.inbox }),
    },
  ),
);
