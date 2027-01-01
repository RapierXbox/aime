import { Fragment, useMemo } from "react";
import { commands, type DraftFields, type View } from "@/bindings";
import { Button } from "@/components/ui/button";
import { editable, unwrap } from "@/lib/drafts";
import { flushAllDrafts, useDraftStore } from "@/lib/DraftStore";
import { useChatView } from "./context";
import { diffWords, type Piece } from "./diff";
import DraftCard from "./DraftCard";
import { errorMessage, useAction } from "./useAction";
import { useDraft } from "./useDraft";

const FIELDS = [
  ["to", "To"],
  ["cc", "Cc"],
  ["bcc", "Bcc"],
  ["subject", "Subject"],
  ["body_text", "Text"],
] as const satisfies readonly (readonly [keyof DraftFields, string])[];

/** The text of the model has none of that */
const isFormatted = (html: string) =>
  /<(?!\/?(?:br|div|p)\b)\/?[a-z]/i.test(html);

const CONTEXT = 60;

/** Long parts that stay the same are cut, so that the change can be found */
function shorten({ kind, text }: Piece, i: number, all: Piece[]) {
  if (kind !== "same" || text.length <= 2 * CONTEXT + 20) return text;
  const head = i === 0 ? "" : text.slice(0, CONTEXT);
  const tail = i === all.length - 1 ? "" : text.slice(-CONTEXT);
  return `${head} … ${tail}`;
}

function Diff({ before, after }: { before: string; after: string }) {
  const pieces = useMemo(() => diffWords(before, after), [before, after]);
  return (
    <p className="max-h-72 overflow-y-auto wrap-anywhere whitespace-pre-wrap">
      {pieces.map((piece, i, all) => {
        const text = shorten(piece, i, all);
        if (piece.kind === "del")
          return (
            <del key={i} className="text-muted-foreground">
              {text}
            </del>
          );
        if (piece.kind === "ins")
          return (
            <Fragment key={i}>
              {all[i - 1]?.kind === "del" &&
                !/\s$/.test(all[i - 1].text) &&
                " "}
              <ins className="bg-ai-soft no-underline">{text}</ins>
            </Fragment>
          );
        return <span key={i}>{text}</span>;
      })}
    </p>
  );
}

export default function Proposal({
  seq,
  callId,
  view: { account_id, draft_id, fields: suggested, accepted },
}: {
  /** of the message */
  seq: number;
  callId: string;
  view: Extract<View, { type: "Proposal" }>;
}) {
  const { chatId, working } = useChatView();
  const {
    draft,
    fields,
    gone,
    error: missing,
  } = useDraft(account_id, draft_id);
  const { busy, error, run } = useAction();

  if (accepted) return <DraftCard accountId={account_id} draftId={draft_id} />;
  if (accepted === false)
    return (
      <p className="border border-border px-3 py-2.5 text-xs text-muted-foreground">
        You kept your version of the draft.
      </p>
    );

  const changed = FIELDS.filter(
    ([field]) => fields && fields[field] !== suggested[field],
  );
  const locked = gone || !draft || !editable(draft);
  const answer = (accept: boolean) =>
    run(async () => {
      // the change is made to what is saved, not to what is being typed
      await flushAllDrafts();
      await unwrap(commands.answerProposal(chatId, seq, callId, accept));
      if (accept)
        useDraftStore
          .getState()
          .adopt(await unwrap(commands.getDraft(draft_id)));
    });

  return (
    <section
      aria-label="Suggested change to your draft"
      className="border border-ai-dot text-xs"
    >
      <div className="space-y-2 px-3 py-2.5 text-sm">
        {!fields && !missing && !gone && (
          <p className="text-muted-foreground">Loading the draft</p>
        )}
        {gone && <p className="text-muted-foreground">Discarded draft</p>}
        {fields && changed.length === 0 && (
          <p className="text-muted-foreground">
            Your draft already says the same.
          </p>
        )}
        {fields &&
          changed.map(([field, name]) => (
            <div key={field}>
              {field !== "body_text" && (
                <p className="text-xs text-muted-foreground">{name}</p>
              )}
              <Diff before={fields[field]} after={suggested[field]} />
            </div>
          ))}
        {fields &&
          fields.body_html !== suggested.body_html &&
          isFormatted(fields.body_html) && (
            <p className="text-xs text-muted-foreground">
              Your text loses its formatting and links with this.
            </p>
          )}
        {(error || missing) && (
          <p role="alert" className="text-xs text-destructive">
            {error ?? errorMessage(missing)}
          </p>
        )}
      </div>
      <div className="flex flex-wrap items-center gap-1 border-t border-border py-1 pr-1 pl-3">
        <span className="flex-1 text-muted-foreground">
          {draft && !gone && locked
            ? "This draft can't be changed anymore"
            : "Suggested by the chat"}
        </span>
        <Button
          variant="ghost"
          size="xs"
          className="rounded-none"
          disabled={busy || working}
          onClick={() => void answer(false)}
        >
          Keep mine
        </Button>
        <Button
          variant="ghost"
          size="xs"
          className="rounded-none font-semibold text-ai hover:text-ai"
          disabled={busy || working || locked}
          onClick={() => void answer(true)}
        >
          Use this
        </Button>
      </div>
    </section>
  );
}
