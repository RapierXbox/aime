import { memo } from "react";
import { ClipboardList, Mail } from "lucide-react";
import type { ChatMessage } from "@/bindings";
import { Bubble, BubbleContent } from "@/components/ui/bubble";
import { Message, MessageContent } from "@/components/ui/message";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { pasteLabel } from "../composer/content";
import { useChatView } from "./context";
import { senderOf, subjectOf } from "./mailText";

const CHIP =
  "mx-0.5 inline-flex h-[22px] max-w-full cursor-pointer items-center gap-1.5 bg-ai-soft px-1.5 align-middle text-xs font-medium text-ai hover:bg-sidebar-accent focus-visible:outline-2 focus-visible:outline-ai-dot";

function MailChip({ n }: { n: number }) {
  const { mails, openMail } = useChatView();
  const mail = mails[n];
  // the message can be here a moment before its mails
  if (!mail) return null;
  return (
    <button
      type="button"
      className={CHIP}
      title={senderOf(mail)}
      onClick={() => openMail(mail)}
    >
      <Mail aria-hidden className="size-3.5 shrink-0" />
      <span className="min-w-0 truncate">{subjectOf(mail)}</span>
    </button>
  );
}

function Paste({ text }: { text: string }) {
  const label = pasteLabel(text);
  return (
    <Popover>
      <PopoverTrigger className={CHIP}>
        <ClipboardList aria-hidden className="size-3.5 shrink-0" />
        {label}
      </PopoverTrigger>
      <PopoverContent
        align="end"
        aria-label={label}
        className="w-96 max-w-[calc(100vw-2rem)] motion-reduce:animate-none!"
      >
        <pre
          tabIndex={0}
          className="max-h-72 overflow-auto font-sans text-xs wrap-break-word whitespace-pre-wrap outline-none"
        >
          {text}
        </pre>
      </PopoverContent>
    </Popover>
  );
}

const UserMessage = memo(function UserMessage({
  message,
}: {
  message: ChatMessage;
}) {
  return (
    <Message align="end">
      <MessageContent>
        <Bubble variant="muted" align="end" className="max-w-[85%]">
          <BubbleContent className="whitespace-pre-wrap">
            {message.parts.map((part, i) => {
              switch (part.type) {
                case "Text":
                case "Picked":
                  return <span key={i}>{part.text}</span>;
                case "Paste":
                  return <Paste key={i} text={part.text} />;
                case "Mail":
                  return <MailChip key={i} n={part.n} />;
                default:
                  return null;
              }
            })}
          </BubbleContent>
        </Bubble>
      </MessageContent>
    </Message>
  );
});
export default UserMessage;
