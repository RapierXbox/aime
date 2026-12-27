import type { DraftFields } from "@/bindings";
import { EmailBodyFrame } from "@/components/page/inbox/MessageView";
import { cleanSubject } from "@/lib/mailFormat";

/**
 * Exactly what is sent, all of it at once: nothing below an edge that could be missed. Addresses are
 * shown as they are, a name alone could be anybody.
 */
export default function SendPreview({
  from,
  fields,
}: {
  from: string;
  fields: DraftFields;
}) {
  const rows = [
    ["From", from],
    ["To", fields.to],
    ["Cc", fields.cc],
    ["Bcc", fields.bcc],
    ["Subject", fields.subject || "(No subject)"],
  ].filter(([, value]) => value.trim() !== "");
  return (
    <div className="w-full min-w-0 text-xs">
      <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1">
        {rows.map(([name, value]) => (
          <div key={name} className="contents">
            <dt className="text-muted-foreground">{name}</dt>
            <dd className="wrap-anywhere text-foreground">
              {cleanSubject(value)}
            </dd>
          </div>
        ))}
      </dl>
      <div
        role="region"
        aria-label="Text of the mail"
        className="mt-2 border-t border-border pt-2 text-sm leading-relaxed wrap-anywhere whitespace-pre-wrap text-foreground"
      >
        {fields.body_text || (
          <span className="text-muted-foreground">No text</span>
        )}
      </div>
      {fields.quote_html !== "" && (
        // the model picks the mail, so it can be another one than the user thinks
        <details open className="mt-2 border-t border-border pt-2">
          <summary className="mb-2 cursor-pointer text-muted-foreground select-none">
            Quoted original
          </summary>
          <EmailBodyFrame html={fields.quote_html} fit />
        </details>
      )}
    </div>
  );
}
