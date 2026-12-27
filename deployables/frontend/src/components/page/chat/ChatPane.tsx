import { lazy, Suspense, useEffect, useState } from "react";
import { ChevronLeft, ChevronRight, X } from "lucide-react";
import type { MailRef, Message } from "@/bindings";
import { Button } from "@/components/ui/button";
import { chatsByMail, keyOf, loadChat, useChatStore } from "@/lib/chats";
import { aiErrorMessage } from "@/lib/models";
import { useNavigationStore } from "@/lib/NavigationStore";
import { subjectOf } from "./blocks/mailText";
import { openMailError } from "./blocks/useAction";
import NewChat from "./NewChat";

// the editor and the markdown renderer are big, the start does not wait for them
const Transcript = lazy(() => import("./Transcript"));
const Composer = lazy(() => import("./Composer"));

type OpenMail = { accountId: string; message: Message };

const MAILS_SHOWN = 2;

export default function ChatPane({
  id,
  beside,
}: {
  /** null until the first message is sent */
  id: string | null;
  /** a mail or draft is visible next to the chat */
  beside: boolean;
}) {
  const panel = useNavigationStore((it) => it.rightPanel);
  const mail = beside && panel?.view === "email" ? panel : null;

  return (
    <section aria-label="Chat" className="flex min-h-0 min-w-0 flex-1 flex-col">
      <ChatHeader id={id} mail={mail} />
      <div className="flex min-h-0 flex-1 flex-col">
        {id === null ? <NewChat mail={mail} /> : <Loaded key={id} id={id} />}
      </div>
      <div className="mx-auto w-full max-w-[660px] shrink-0 px-[18px] pt-1 pb-3">
        <Suspense fallback={null}>
          <Composer chatId={id} />
        </Suspense>
      </div>
    </section>
  );
}

const Loading = () => (
  // most chats are there at once, so this only shows if it takes longer
  <p
    role="status"
    className="p-4 text-sm text-muted-foreground animate-in delay-300 fill-mode-both fade-in motion-reduce:animate-none"
  >
    Loading chat…
  </p>
);

function Loaded({ id }: { id: string }) {
  const loaded = useChatStore((it) => it.contents[id]?.loaded ?? false);
  const [error, setError] = useState<unknown>(null);

  useEffect(() => {
    loadChat(id).catch(setError);
  }, [id]);

  const retry = () => {
    setError(null);
    loadChat(id).catch(setError);
  };

  if (error !== null)
    return (
      <div
        role="alert"
        className="flex flex-wrap items-center gap-2 p-4 text-sm text-destructive"
      >
        {aiErrorMessage(error)}
        <Button
          variant="outline"
          size="xs"
          className="rounded-none text-foreground"
          onClick={retry}
        >
          Try again
        </Button>
      </div>
    );
  if (!loaded) return <Loading />;
  return (
    <Suspense fallback={<Loading />}>
      <Transcript chatId={id} />
    </Suspense>
  );
}

function ChatHeader({
  id,
  mail,
}: {
  id: string | null;
  mail: OpenMail | null;
}) {
  const chat = useChatStore((it) => it.chats?.find((chat) => chat.id === id));
  const closeChat = useNavigationStore((it) => it.closeChat);

  return (
    <header className="shrink-0 border-b border-border">
      <div className="mx-auto w-full max-w-[660px] px-[18px] py-1">
        <div className="flex h-7 items-center gap-2">
          <h2 className="min-w-0 flex-1 truncate text-sm font-semibold">
            {chat?.title || "New chat"}
          </h2>
          {id !== null && mail && <Siblings id={id} mail={mail} />}
          <Button
            variant="ghost"
            size="icon-xs"
            className="-mr-1 rounded-none text-muted-foreground"
            aria-label="Close chat"
            title="Close chat"
            onClick={closeChat}
          >
            <X />
          </Button>
        </div>
        {chat && chat.mails.length > 0 && (
          <UsedMails key={id} mails={chat.mails} />
        )}
      </div>
    </header>
  );
}

/** Steps through the chats that used the open mail */
function Siblings({ id, mail }: { id: string; mail: OpenMail }) {
  const chats = useChatStore((it) => it.chats);
  const siblings =
    chatsByMail(chats ?? []).get(
      keyOf(mail.accountId, mail.message.provider_msg_id),
    ) ?? [];
  const at = siblings.findIndex((it) => it.id === id);
  if (at === -1 || siblings.length < 2) return null;

  // openChat would also change what is open beside it
  const step = (by: number) =>
    useNavigationStore.setState({ chat: { id: siblings[at + by].id } });
  return (
    <div className="flex shrink-0 items-center gap-1 text-xs text-muted-foreground">
      <Button
        variant="ghost"
        size="icon-xs"
        className="rounded-none aria-disabled:opacity-50"
        aria-label="Previous chat on this mail"
        // disabled for real, it would lose the focus with the last step
        aria-disabled={at === 0}
        onClick={() => at > 0 && step(-1)}
      >
        <ChevronLeft />
      </Button>
      {at + 1} of {siblings.length} on this mail
      <Button
        variant="ghost"
        size="icon-xs"
        className="rounded-none aria-disabled:opacity-50"
        aria-label="Next chat on this mail"
        aria-disabled={at === siblings.length - 1}
        onClick={() => at < siblings.length - 1 && step(1)}
      >
        <ChevronRight />
      </Button>
    </div>
  );
}

function UsedMails({ mails }: { mails: MailRef[] }) {
  const openMail = useNavigationStore((it) => it.openMail);
  const [all, setAll] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const hidden = all ? 0 : Math.max(0, mails.length - MAILS_SHOWN);

  return (
    <div className="pb-1 text-xs text-muted-foreground">
      <div className="flex max-h-24 flex-wrap gap-x-2 gap-y-0.5 overflow-y-auto">
        <span>Uses</span>
        {(all ? mails : mails.slice(0, MAILS_SHOWN)).map((mail) => (
          <button
            key={mail.n}
            type="button"
            className="max-w-56 cursor-pointer truncate underline underline-offset-2 hover:text-foreground"
            onClick={() => {
              setError(null);
              openMail(mail.account_id, mail.message_id).catch((e) =>
                setError(openMailError(e)),
              );
            }}
          >
            {subjectOf(mail)}
          </button>
        ))}
        {hidden > 0 && (
          <button
            type="button"
            className="cursor-pointer hover:text-foreground"
            aria-label={`Show ${hidden} more`}
            title={`Show ${hidden} more`}
            onClick={() => setAll(true)}
          >
            +{hidden}
          </button>
        )}
      </div>
      {error && (
        <p role="alert" className="pt-1 text-destructive">
          {error}
        </p>
      )}
    </div>
  );
}
