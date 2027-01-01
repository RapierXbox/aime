import { memo, useMemo, useState } from "react";
import { Brain } from "lucide-react";
import type { ChatMessage, ChatStatus, MailRef, Part } from "@/bindings";
import { Button } from "@/components/ui/button";
import {
  MessageScroller,
  MessageScrollerButton,
  MessageScrollerContent,
  MessageScrollerItem,
  MessageScrollerProvider,
  MessageScrollerViewport,
} from "@/components/ui/message-scroller";
import { TooltipProvider } from "@/components/ui/tooltip";
import {
  Trace,
  TraceCollapsible,
  TraceCollapsibleContent,
  TraceCollapsibleTrigger,
  TraceIcon,
  TraceLine,
  TraceTitle,
} from "@/components/ui/trace";
import { useChatStore, type ChatContent } from "@/lib/chats";
import { useNavigationStore } from "@/lib/NavigationStore";
import { cn } from "@/lib/utils";
import { AnswerFooter, Problem } from "./blocks/AnswerEnd";
import { numbersOf, withoutCitations, withoutHalf } from "./blocks/citations";
import { AnswerContext, ChatContext } from "./blocks/context";
import { turnsOf } from "./blocks/turns";
import { errorMessage, openMailError } from "./blocks/useAction";
import UserMessage from "./blocks/UserMessage";
import Markdown from "./Markdown";
import ToolLine from "./ToolLine";

const ENTER =
  "animate-in fade-in-0 slide-in-from-bottom-2 duration-200 motion-reduce:animate-none";

function Thinking({ text, running }: { text: string; running: boolean }) {
  return (
    <Trace>
      <TraceCollapsible>
        <TraceCollapsibleTrigger>
          <TraceLine
            status={running ? "running" : undefined}
            className="text-xs"
          >
            <TraceIcon>
              <Brain className="size-3.5" />
            </TraceIcon>
            <TraceTitle>{running ? "Thinking" : "Thought"}</TraceTitle>
          </TraceLine>
        </TraceCollapsibleTrigger>
        <TraceCollapsibleContent className="max-h-72 overflow-y-auto text-xs whitespace-pre-wrap">
          {text}
        </TraceCollapsibleContent>
      </TraceCollapsible>
    </Trace>
  );
}

/** Some of a step can be empty, for example thoughts that a provider keeps to itself */
const isShown = (part: Part) =>
  (part.type !== "Text" && part.type !== "Thinking") || part.text.trim() !== "";

const Step = memo(function Step({
  message,
  streaming,
  fresh,
}: {
  message: ChatMessage;
  streaming: boolean;
  fresh: boolean;
}) {
  return message.parts.map((part, i, all) => {
    if (!isShown(part)) return null;
    const running = streaming && i === all.length - 1;
    const content = () => {
      switch (part.type) {
        case "Text":
          return <Markdown text={part.text} streaming={running} />;
        case "Thinking":
          return <Thinking text={part.text} running={running} />;
        case "Tool":
          return <ToolLine seq={message.seq} call={part} />;
        default:
          return null;
      }
    };
    return (
      <div key={i} className={cn("min-w-0", fresh && ENTER)}>
        {content()}
      </div>
    );
  });
});

const SETTLED = ["Done", "Denied", "Failed"];

/** Between two steps nothing else on the screen says that it goes on */
function isQuiet(steps: ChatMessage[]) {
  const part = steps.at(-1)?.parts.at(-1);
  if (!part || !isShown(part)) return true;
  return part.type === "Tool" && SETTLED.includes(part.state.type);
}

const Busy = () => (
  <p
    role="status"
    className="flex animate-in items-center gap-2 text-xs text-ai delay-300 duration-200 fill-mode-backwards fade-in-0 motion-reduce:animate-none"
  >
    <span
      aria-hidden
      className="size-[7px] animate-pulse border-[1.5px] border-ai motion-reduce:animate-none"
    />
    <span className="shimmer motion-reduce:shimmer-none">Working</span>
  </p>
);

type AnswerProps = {
  steps: ChatMessage[];
  picked: string[];
  mails: Record<number, MailRef>;
  /** null for all but the last answer, only that one can go on */
  status: ChatStatus | null;
  openedAt: number;
};

const Answer = memo(
  function Answer({ steps, picked, mails, status, openedAt }: AnswerProps) {
    const last = steps.at(-1);
    const working = status === "Working";
    const texts = useMemo(
      () =>
        steps.flatMap(({ parts }) =>
          parts.flatMap((it) => (it.type === "Text" ? [it.text] : [])),
        ),
      [steps],
    );
    const view = useMemo(
      () => ({
        numbers: numbersOf(texts, mails),
        open: status === "Idle",
        picked,
      }),
      [texts, mails, status, picked],
    );
    const ended = status === null || status === "Idle";
    return (
      <AnswerContext value={view}>
        <div className="flex min-w-0 flex-col gap-3">
          {steps.map((message) => (
            <Step
              key={message.seq}
              message={message}
              streaming={working && message === last}
              fresh={message.created_at > openedAt}
            />
          ))}
          {working && isQuiet(steps) && <Busy />}
          {status === "Idle" && last?.problem && (
            <Problem problem={last.problem} />
          )}
          {ended && (
            <AnswerFooter
              model={steps.findLast((it) => it.model)?.model ?? null}
              text={withoutCitations(withoutHalf(texts.join("\n\n"))).trim()}
            />
          )}
        </div>
      </AnswerContext>
    );
  },
  // the lists are made anew with every update, the messages in them are not
  (a, b) =>
    a.status === b.status &&
    a.mails === b.mails &&
    a.openedAt === b.openedAt &&
    a.picked.join("\n") === b.picked.join("\n") &&
    a.steps.length === b.steps.length &&
    a.steps.every((it, i) => it === b.steps[i]),
);

function Messages({
  chatId,
  content: { messages, mails },
}: {
  chatId: string;
  content: ChatContent;
}) {
  const status = useChatStore(
    (it) => it.chats?.find(({ id }) => id === chatId)?.status ?? "Idle",
  );
  // what was there before the chat was opened does not move
  const [openedAt] = useState(() => Date.now());
  const [error, setError] = useState<string | null>(null);
  const working = status === "Working";

  const view = useMemo(() => {
    const open = (opened: Promise<void>, describe: (e: unknown) => string) => {
      setError(null);
      opened.catch((e: unknown) => setError(describe(e)));
    };
    const { openMail, selectDraft } = useNavigationStore.getState();
    return {
      chatId,
      mails,
      working,
      openMail: (mail: MailRef) =>
        open(openMail(mail.account_id, mail.message_id), openMailError),
      openDraft: (accountId: string, draftId: string) =>
        open(selectDraft(accountId, draftId), errorMessage),
    };
  }, [chatId, mails, working]);

  const turns = turnsOf(messages, working);
  return (
    <ChatContext value={view}>
      <TooltipProvider delayDuration={200}>
        <div className="flex min-h-0 min-w-0 flex-1 flex-col">
          <MessageScrollerProvider
            autoScroll
            defaultScrollPosition="last-anchor"
            scrollPreviousItemPeek={64}
          >
            <MessageScroller className="h-auto flex-1">
              <MessageScrollerViewport aria-label="Chat messages">
                <MessageScrollerContent
                  aria-busy={working}
                  className="mx-auto w-full max-w-[660px] gap-4 px-[18px] pt-5 pb-6"
                >
                  {turns.map((turn, i) =>
                    turn.type === "User" ? (
                      <MessageScrollerItem
                        key={turn.key}
                        messageId={turn.key}
                        scrollAnchor
                        className={cn(
                          turn.message.created_at > openedAt && ENTER,
                        )}
                      >
                        <UserMessage message={turn.message} />
                      </MessageScrollerItem>
                    ) : (
                      <MessageScrollerItem key={turn.key} messageId={turn.key}>
                        <Answer
                          steps={turn.steps}
                          picked={turn.picked}
                          mails={mails}
                          status={i === turns.length - 1 ? status : null}
                          openedAt={openedAt}
                        />
                      </MessageScrollerItem>
                    ),
                  )}
                </MessageScrollerContent>
              </MessageScrollerViewport>
              <MessageScrollerButton className="rounded-none" />
            </MessageScroller>
          </MessageScrollerProvider>
          {error && (
            <div
              role="alert"
              className="flex shrink-0 items-center gap-2 border-t border-border px-[18px] py-1.5 text-xs text-destructive"
            >
              <span className="min-w-0 flex-1">{error}</span>
              <Button
                variant="ghost"
                size="xs"
                className="rounded-none"
                onClick={() => setError(null)}
              >
                Close
              </Button>
            </div>
          )}
        </div>
      </TooltipProvider>
    </ChatContext>
  );
}

export default function Transcript({ chatId }: { chatId: string }) {
  const content = useChatStore((it) => it.contents[chatId]);
  if (!content?.loaded) return null;
  // another chat starts with its own scroll position
  return <Messages key={chatId} chatId={chatId} content={content} />;
}
