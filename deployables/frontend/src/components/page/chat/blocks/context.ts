import { createContext, useContext } from "react";
import type { MailRef } from "@/bindings";

type ChatView = {
  chatId: string;
  mails: Record<number, MailRef>;
  /** nothing can be decided while the model works */
  working: boolean;
  openMail: (mail: MailRef) => void;
  openDraft: (accountId: string, draftId: string) => void;
};

type AnswerView = {
  /** what the cited mails are called in this answer */
  numbers: Map<number, number>;
  /** the last thing in the chat, and it is the turn of the user */
  open: boolean;
  /** the directions the user picked after it */
  picked: string[];
};

export const ChatContext = createContext<ChatView>({
  chatId: "",
  mails: {},
  working: false,
  openMail: () => {},
  openDraft: () => {},
});

export const AnswerContext = createContext<AnswerView>({
  numbers: new Map(),
  open: false,
  picked: [],
});

export const useChatView = () => useContext(ChatContext);
export const useAnswerView = () => useContext(AnswerContext);
