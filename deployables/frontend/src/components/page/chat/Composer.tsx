import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";
import { useQueryClient } from "@tanstack/react-query";
import { ArrowUp, Square } from "lucide-react";
import { PointApi, type TRange, type Value } from "platejs";
import {
  Plate,
  PlateContent,
  usePlateEditor,
  type PlateEditor,
} from "platejs/react";
import { commands, type ModelStop, type NewPart } from "@/bindings";
import { Button } from "@/components/ui/button";
import { useChatStore } from "@/lib/chats";
import {
  NEW,
  pickModel,
  sendMessage,
  share,
  takeMentions,
  unsent,
  useComposerStore,
  useCurrentStop,
  useSharedFrom,
} from "@/lib/composer";
import { unwrap } from "@/lib/drafts";
import { aiErrorMessage, useAiSettings, useProviders } from "@/lib/models";
import { useNavigationStore } from "@/lib/NavigationStore";
import { errorMessage } from "./blocks/useAction";
import { emptyValue, mailsOf, sameMail, toParts } from "./composer/content";
import { insertMails, insertText } from "./composer/editor";
import { MentionMenu } from "./composer/MentionMenu";
import {
  knownMails,
  matchMails,
  mentionQuery,
  optionId,
  type FoundMail,
} from "./composer/mentions";
import { PlanUsage } from "./composer/PlanUsage";
import { PLUGINS } from "./composer/plugins";
import ModelGauge from "./ModelGauge";
import PermissionPicker from "./PermissionPicker";

/** An @ in front of the caret and what is typed after it */
type Trigger = {
  range: TRange;
  query: string;
  /** which of the mails Enter takes */
  active: number;
  closed: boolean;
};

function triggerAt(editor: PlateEditor): Trigger | null {
  const caret = editor.selection?.anchor;
  if (!caret || !editor.api.isCollapsed()) return null;
  const before = editor.api.string({
    anchor: { ...caret, offset: 0 },
    focus: caret,
  });
  const query = mentionQuery(before);
  if (query === null) return null;
  const anchor = { ...caret, offset: caret.offset - query.length - 1 };
  return {
    range: { anchor, focus: caret },
    query,
    active: 0,
    closed: false,
  };
}

/** The box can be closed and opened again until this is done, so the outcome is kept in `unsent` */
async function sendBox(
  key: string,
  value: Value,
  parts: NewPart[],
  stop: ModelStop,
) {
  const mark = (busy: boolean, done: number) =>
    useComposerStore.setState(({ sends }) => {
      const count = (sends[key]?.count ?? 0) + done;
      return { sends: { ...sends, [key]: { busy, count } } };
    });
  mark(true, 0);
  try {
    await sendMessage(parts, stop);
    unsent.delete(key);
  } catch (e) {
    unsent.set(key, { value, error: errorMessage(e) });
  }
  mark(false, 1);
}

export default function Composer({ chatId }: { chatId: string | null }) {
  const key = chatId ?? NEW;
  const sent = useComposerStore((it) => it.sends[key]?.count ?? 0);
  // every chat has a box of its own, with its own undo history. After sending a new one shows what is left
  return <MessageBox key={`${key} ${sent}`} chatId={chatId} />;
}

function MessageBox({ chatId }: { chatId: string | null }) {
  const key = chatId ?? NEW;
  const client = useQueryClient();
  const status = useChatStore(
    (it) => it.chats?.find((chat) => chat.id === chatId)?.status,
  );
  const waiting = useComposerStore((it) => it.waiting);
  const stop = useCurrentStop();
  const settings = useAiSettings();
  const providers = useProviders();
  const openSettings = useNavigationStore((it) => it.openSettings);
  const newChat = useNavigationStore((it) => it.newChat);

  const editor = usePlateEditor({
    plugins: PLUGINS,
    value: unsent.get(key)?.value ?? emptyValue(),
  });
  const [value, setValue] = useState<Value>(editor.children);
  const [error, setError] = useState(unsent.get(key)?.error ?? null);
  const sending = useComposerStore((it) => it.sends[key]?.busy ?? false);
  const [trigger, setTrigger] = useState<Trigger | null>(null);
  const pasteAsText = useRef(false);

  const loadError = settings.error ?? providers.error;
  const noModel =
    settings.isSuccess &&
    providers.isSuccess &&
    (stop === null || providers.data.length === 0);
  const working = status === "Working";
  const sharedFrom = useSharedFrom(chatId);
  const nameOf = (id: string) =>
    providers.data?.find((it) => it.id === id)?.name ?? "another provider";
  const parts = toParts(value);
  const canSend =
    parts.length > 0 &&
    stop !== null &&
    sharedFrom === null &&
    !noModel &&
    !working &&
    !sending;

  const menuId = useId();
  const searching = trigger !== null && !trigger.closed && !sending;
  const known = useMemo(
    () => (searching ? knownMails(client, chatId) : []),
    [searching, client, chatId],
  );
  const found = searching
    ? matchMails(known, trigger.query, mailsOf(value))
    : [];
  const menuOpen = found.length > 0;
  const active = Math.min(trigger?.active ?? 0, found.length - 1);
  const mentionStart = trigger?.range.anchor;
  const anchorRect = useCallback(
    () =>
      (mentionStart &&
        editor.api
          .toDOMRange({ anchor: mentionStart, focus: mentionStart })
          ?.getBoundingClientRect()) ??
      new DOMRect(),
    [editor, mentionStart],
  );

  // the box is locked while it sends, and takes the keyboard back unless it is used elsewhere
  useEffect(() => {
    if (sending) return;
    if (chatId === null || document.activeElement === document.body)
      editor.tf.focus({ edge: "endEditor" });
  }, [sending, chatId, editor]);

  useEffect(() => {
    if (sending || waiting.length === 0) return;
    const mails = takeMentions().filter(
      (mail, i, all) =>
        ![...mailsOf(editor.children), ...all.slice(0, i)].some((it) =>
          sameMail(it, mail),
        ),
    );
    if (mails.length > 0) {
      // a click on a chip selects it, and what is selected would be replaced
      editor.tf.collapse({ edge: "end" });
      insertMails(editor, mails);
    }
    editor.tf.focus();
  }, [waiting, sending, editor]);

  const setActive = (to: number) =>
    setTrigger((it) => it && { ...it, active: to });
  const closeMenu = () => setTrigger((it) => it && { ...it, closed: true });
  const pick = (mail: FoundMail) => {
    if (!trigger) return;
    editor.tf.select(trigger.range);
    insertMails(editor, [mail]);
    editor.tf.focus();
  };

  const send = () => {
    if (!canSend) return;
    setError(null);
    void sendBox(key, value, parts, stop);
  };

  const stopWorking = async () => {
    if (chatId === null) return;
    setError(null);
    try {
      await unwrap(commands.stopChat(chatId));
    } catch (e) {
      setError(aiErrorMessage(e));
    }
  };

  // WebView2 sends a paste event for this, WKWebView does nothing on its own
  const pasteText = () => {
    pasteAsText.current = true;
    setTimeout(async () => {
      if (!pasteAsText.current) return;
      pasteAsText.current = false;
      try {
        insertText(editor, await navigator.clipboard.readText());
      } catch {
        setError("Could not read the clipboard.");
      }
    }, 50);
  };

  // true tells the editor that the key is taken care of
  const onKeyDown = (e: KeyboardEvent): boolean | undefined => {
    // buttons in chips and what they open have keys of their own
    if (e.target !== e.currentTarget) return;
    // 229: WebKit ends the composition before it sends the Enter that did it
    if (e.nativeEvent.isComposing || e.keyCode === 229) return;
    if (e.key.toLowerCase() === "v" && e.shiftKey && (e.metaKey || e.ctrlKey)) {
      pasteText();
      return;
    }
    if (menuOpen) {
      const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
      if (step) {
        e.preventDefault();
        setActive((active + step + found.length) % found.length);
        return true;
      }
      if ((e.key === "Enter" && !e.shiftKey) || e.key === "Tab") {
        e.preventDefault();
        pick(found[active]);
        return true;
      }
    }
    if (e.key !== "Enter") return;
    e.preventDefault();
    if (e.shiftKey) editor.tf.insertBreak();
    else send();
    return true;
  };

  return (
    <div className="flex flex-col gap-1.5">
      {chatId && stop && sharedFrom && !working && (
        <div
          role="status"
          className="flex flex-wrap items-center gap-2 border border-border px-3 py-2 text-xs animate-in fade-in motion-reduce:animate-none"
        >
          <p className="min-w-48 flex-1">
            This chat ran on {nameOf(sharedFrom)} so far.{" "}
            {nameOf(stop.provider)} would get all of it, with the mail it has
            read.
          </p>
          <Button
            variant="outline"
            size="xs"
            className="rounded-none"
            onClick={() => share(chatId, stop)}
          >
            Share the chat
          </Button>
          <Button
            variant="outline"
            size="xs"
            className="rounded-none"
            onClick={() => {
              newChat();
              pickModel(stop);
            }}
          >
            New chat
          </Button>
        </div>
      )}
      <div className="border border-border bg-background focus-within:border-ring">
        <Plate
          editor={editor}
          readOnly={sending}
          onChange={() =>
            setTrigger((old) => {
              const next = triggerAt(editor);
              if (!next || !old) return next;
              const same = PointApi.equals(old.range.anchor, next.range.anchor);
              return {
                ...next,
                closed: same && old.closed,
                active: old.query === next.query ? old.active : 0,
              };
            })
          }
          onValueChange={({ value }) => {
            unsent.set(key, { value, error: null });
            setValue(value);
            setError(null);
          }}
        >
          <PlateContent
            aria-label="Message"
            aria-busy={sending}
            role={menuOpen ? "combobox" : "textbox"}
            aria-multiline={menuOpen ? undefined : true}
            aria-autocomplete="list"
            aria-haspopup="listbox"
            aria-expanded={menuOpen ? true : undefined}
            aria-controls={menuOpen ? menuId : undefined}
            aria-activedescendant={
              menuOpen ? optionId(menuId, active) : undefined
            }
            placeholder="Ask anything. Shift-click a mail to mention it"
            className="max-h-65 min-h-11 overflow-y-auto px-3 py-2.5 text-sm leading-6 wrap-break-word outline-none aria-busy:opacity-60 **:data-slate-placeholder:truncate **:data-slate-placeholder:text-muted-foreground **:data-slate-placeholder:opacity-100!"
            onBlur={() => setTrigger(null)}
            onKeyDown={onKeyDown}
            onPaste={(e) => {
              if (!pasteAsText.current) return;
              pasteAsText.current = false;
              e.preventDefault();
              insertText(editor, e.clipboardData.getData("text/plain"));
              return true;
            }}
          />
          {menuOpen && (
            <MentionMenu
              id={menuId}
              anchorRect={anchorRect}
              mails={found}
              active={active}
              onActive={setActive}
              onPick={pick}
              onClose={closeMenu}
            />
          )}
        </Plate>
        <div className="flex flex-wrap items-center gap-x-1 px-1.5 pb-1.5">
          {noModel ? (
            <Button
              variant="outline"
              className="rounded-none"
              onClick={() => openSettings("models")}
            >
              Set up a model
            </Button>
          ) : (
            <ModelGauge />
          )}
          <PermissionPicker chatId={chatId} />
          {working ? (
            <Button
              variant="outline"
              size="icon"
              className="ml-auto rounded-none"
              aria-label="Stop"
              title="Stop"
              onClick={() => void stopWorking()}
            >
              <Square className="size-3 fill-current" />
            </Button>
          ) : (
            <Button
              size="icon"
              className="ml-auto rounded-none bg-ai text-ai-foreground hover:bg-ai/90"
              aria-label="Send"
              title="Send"
              disabled={!canSend}
              onClick={send}
            >
              <ArrowUp />
            </Button>
          )}
        </div>
      </div>
      {error && (
        <p role="alert" className="text-xs text-destructive">
          {error}
        </p>
      )}
      {loadError && (
        <p role="alert" className="text-xs text-destructive">
          {aiErrorMessage(loadError)}{" "}
          <button
            type="button"
            className="underline underline-offset-2"
            onClick={() => {
              void settings.refetch();
              void providers.refetch();
            }}
          >
            Try again
          </button>
        </p>
      )}
      {noModel && (
        <p role="status" className="text-xs text-muted-foreground">
          You need a model before you can send a message.
        </p>
      )}
      {status === "NeedsApproval" && (
        <p role="status" className="text-xs text-muted-foreground">
          Sending a message declines what is waiting for you.
        </p>
      )}
      {providers.data?.find((it) => it.id === stop?.provider)?.kind ===
        "ChatGpt" && <PlanUsage />}
    </div>
  );
}
