import { commands, type Message } from "@/bindings";
import { qk } from "@/lib/queryKeys";
import { useQuery } from "@tanstack/react-query";
import React, { useEffect, useState } from "react";
import { markReadAfterDelay } from "@/lib/readState";
import { useNavigationStore } from "@/lib/NavigationStore";
import { emailError } from "@/lib/drafts";
import { mentionMail, mentionOf } from "@/lib/composer";
import { Button } from "@/components/ui/button";
import DOMPurify from "dompurify";
import { DevOnly } from "@/components/dev/DevOnly";
import { supportsDarkMode } from "@/lib/emailColorScheme";
import {
  cleanSubject,
  senderAddress,
  sentDate,
} from "@/lib/mailFormat";
import { ChevronDown, Forward, MessageSquarePlus, Reply, ReplyAll, X } from "lucide-react";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { useTrustedSenders } from "@/lib/trustedSenders";

// email links must never navigate anywhere, so strip hrefs at sanitize time.
// The target is kept in data-href, to show it and let the user copy it
DOMPurify.addHook("afterSanitizeAttributes", (node) => {
  // never trust a data-href that the mail brought along
  node.removeAttribute("data-href");
  // a title inside a link would hide the real target in the tooltip
  if (node.parentElement?.closest("[data-href]")) node.removeAttribute("title");
  // lower case: svg <a> reports "a", and <area> is a link too
  const tag = node.nodeName.toLowerCase();
  const isLink = tag === "a" || tag === "area";
  const href =
    node.getAttribute("href") ?? node.getAttribute("xlink:href") ?? "";
  // WebKit follows href on MathML elements too, so only svg images and
  // references within the document keep theirs
  if (!isLink && (["image", "feimage"].includes(tag) || href.startsWith("#")))
    return;
  node.removeAttribute("href");
  node.removeAttribute("xlink:href");
  if (!isLink) return;
  node.removeAttribute("target");
  const url = linkTarget(href);
  if (url === null) return;
  node.setAttribute("data-href", url);
  node.setAttribute("title", url);
  node.setAttribute("tabindex", "0");
});

// normalized, so lookalike host names show as punycode and invisible or right to
// left characters are escaped instead of reordering what the user reads
function linkTarget(href: string) {
  if (!/^\s*(https?|mailto):/i.test(href)) return null;
  try {
    return new URL(href.trim()).href;
  } catch {
    return null;
  }
}

// A sandbox does not stop a document from fetching images, fonts or CSS, so the
// frame gets its own policy. Without it, opening a mail tells the sender
// (tracking pixel) when and from which IP it was read
const contentPolicy = (remoteImages: boolean) =>
  `default-src 'none'; style-src 'unsafe-inline'; font-src data:; form-action 'none'; img-src data:${remoteImages ? " https: http:" : ""}`;

// only decides whether to offer "Load images", the policy above does the blocking
const hasRemoteImages = (html: string) =>
  /(?:\s(?:src|srcset|background|poster)\s*=\s*["']?|<(?:fe)?image\s[^>]*href\s*=\s*["']?|url\(\s*(?:["']|&quot;)?)\s*(?:https?:)?\/\//i.test(
    html,
  );

export const MessageViewHeader: React.FC<{ message: Message, accountId: string }> =
  ({ message }) => {
    const date = sentDate(message.date_header, message.internal_date);
    return (
      <div className="p-4 space-y-1 border-b border-border">
        <p className="text-sm font-semibold">{cleanSubject(message.subject ?? "")}</p>
        <p className="text-xs text-muted-foreground">
          From: {message.from_addr}
        </p>
        {message.to_addrs && (
          <p className="text-xs text-muted-foreground">
            To: {message.to_addrs}
          </p>
        )}
        {message.cc_addrs && (
          <p className="text-xs text-muted-foreground">
            Cc: {message.cc_addrs}
          </p>
        )}
        {date && (
          <p className="text-xs text-muted-foreground">
            {date.toLocaleString("de-DE")}
          </p>
        )}
        <DevOnly><DevEmailHeader message={message} /></DevOnly>
      </div>
    );
  }
  ;

const pickBody = (contents: Message["contents"]) =>
  contents.find((c) => c.mime_type === "text/html") ??
  contents.find((c) => c.mime_type === "text/plain") ??
  null;

// an isolated document has no app CSS to inherit, so the browser default
// (serif) shows through for mail that doesn't set its own font; this matches
// the app's sans-serif default without leaking further into the email's cascade
const DEFAULT_BODY_STYLE =
  "font-family: ui-sans-serif, system-ui, sans-serif; font-size: 14px;";

// isolates email HTML in its own document so <style>/font-family rules can't
// leak into the app chrome; sandboxed with no scripts, and nothing is fetched
// from the network until the user asks for the images.
// fills the available space and scrolls internally, or with `fit` grows to its
// content height so it scrolls with the surrounding page.
// Callers key this per mail, so "Load images" does not carry over to the next one
export const EmailBodyFrame: React.FC<{ html: string; fit?: boolean; from?: string | null }> = React.memo(({ html, fit, from }) => {
  // dark-safe mail follows the app theme on a transparent canvas; everything else
  // is pinned to light on white paper, since its colors assume a white background
  const scheme = supportsDarkMode(html) ? "light dark" : "light";
  // WHOLE_DOCUMENT keeps <html>/<body> attributes: mail often hangs its dark-mode
  // class and background on <body>, and a fragment sanitize drops them
  const clean = React.useMemo(
    () => DOMPurify.sanitize(html, { WHOLE_DOCUMENT: true }),
    [html],
  );
  const address = senderAddress(from ?? "");
  const trusted = useTrustedSenders((s) => address !== null && s.entries.includes(address));
  const trust = useTrustedSenders((s) => s.trust);
  const [loaded, setImages] = useState(false);
  const images = loaded || trusted;
  const [link, setLink] = useState<string | null>(null);

  // the frame runs no scripts, but the app can listen inside it
  const watchLinks = (doc: Document) => {
    const open = (e: Event) => {
      // no instanceof: the frame has its own globals
      const target = e.target as Element | null;
      const url = target?.closest?.("[data-href]")?.getAttribute("data-href");
      if (url) setLink(url);
    };
    doc.addEventListener("click", open);
    doc.addEventListener("keydown", (e) => {
      if (e.key === "Enter") open(e);
    });
  };

  return (
    <div className={fit ? "flex flex-col" : "h-full flex flex-col"}>
      {!images && hasRemoteImages(clean) && (
        <div className="shrink-0 flex flex-wrap items-center gap-2 mb-2 px-2 py-1 border border-border text-xs text-muted-foreground">
          <span>Remote images are blocked to stop tracking.</span>
          <Button variant="outline" size="xs" className="ml-auto rounded-none" onClick={() => setImages(true)}>
            Load images
          </Button>
          {address !== null && (
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <Button variant="outline" size="icon-xs" className="-ml-2 border-l-0 rounded-none" aria-label="Image options">
                  <ChevronDown />
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="end" className="w-auto rounded-none shadow-none">
                <DropdownMenuItem className="rounded-none text-xs" onSelect={() => trust(address)}>
                  Always load images from {address}
                </DropdownMenuItem>
              </DropdownMenuContent>
            </DropdownMenu>
          )}
        </div>
      )}
      {link !== null && <LinkBar url={link} onClose={() => setLink(null)} />}
      <iframe
        sandbox="allow-same-origin"
        title="Message content"
        className={fit ? "w-full border-0" : "w-full flex-1 min-h-0 border-0"}
        // must match the document's scheme, or the browser paints an opaque canvas behind it
        style={{ colorScheme: scheme }}
        // fit: flow-root keeps child margins/floats inside body so offsetHeight is the full
        // content height; vertical overflow hidden so only wide content scrolls (sideways) here.
        // the policy has to come first, it does not cover what was parsed before it
        srcDoc={`<meta http-equiv="Content-Security-Policy" content="${contentPolicy(images)}"><meta name="referrer" content="no-referrer"><style>:root{color-scheme:${scheme}${scheme === "light" ? ";background:#fff" : ""}}body{${DEFAULT_BODY_STYLE}}[data-href]{cursor:pointer;text-decoration:underline}::-webkit-scrollbar{width:8px;height:8px}::-webkit-scrollbar-track,::-webkit-scrollbar-corner{background:transparent}::-webkit-scrollbar-thumb{background-color:rgba(128,128,128,.45);background-clip:content-box;border:2px solid transparent;border-radius:4px}${fit ? "html{overflow-x:auto;overflow-y:hidden}body{display:flow-root}" : ""}</style>${clean}`}
        onLoad={(e) => {
          const frame = e.currentTarget;
          const doc = frame.contentDocument;
          if (!doc) return;
          watchLinks(doc);
          if (!fit) return;
          const root = doc.documentElement;
          // re-fit when a width change reflows the content. The scroll height has what sticks out of a box
          // as well, but is never smaller than the frame
          new ResizeObserver(() => {
            frame.style.height = "0";
            frame.style.height = `${Math.max(root.offsetHeight, root.scrollHeight)}px`;
          }).observe(root);
        }}
      />
    </div>
  );
});

// where a clicked link would lead. The text of a link says nothing about that
function LinkBar({ url, onClose }: { url: string; onClose: () => void }) {
  const [copied, setCopied] = useState<string | null>(null);
  return (
    <div role="status" className="shrink-0 flex items-center gap-2 mb-2 px-2 py-1 border border-border text-xs">
      <span className="min-w-0 max-h-24 overflow-y-auto break-all select-all">{url}</span>
      <Button
        variant="outline"
        size="xs"
        className="ml-auto rounded-none"
        onClick={() => void navigator.clipboard.writeText(url).then(() => setCopied(url), () => {})}
      >
        {copied === url ? "Copied" : "Copy link"}
      </Button>
      <Button variant="ghost" size="icon-xs" className="rounded-none" aria-label="Close link" onClick={onClose}>
        <X />
      </Button>
    </div>
  );
}

// headers come from the list row in the nav store, so they paint immediately;
// only the bodies are fetched here
export const MessageView: React.FC<{ accountId: string; message: Message }> =
  React.memo(({ accountId, message }) => {
    const msgId = message.provider_msg_id ?? null;

    const q = useQuery({
      queryKey: qk.message(accountId, msgId ?? ""),
      queryFn: async () => {
        const res = await commands.getMessage(accountId, msgId!);
        if (res.status === "error") throw res.error;
        return res.data;
      },
      enabled: msgId !== null,
    });

    const body = q.data ? pickBody(q.data.contents) : null;

    // `message` is the list row as clicked, not the refetched one, so marking the
    // open message unread doesn't restart the timer. Clicking the row again does.
    useEffect(() => {
      if (msgId === null || !message.label_ids.includes("UNREAD")) return;
      return markReadAfterDelay(accountId, msgId);
    }, [accountId, msgId, message]);

    return (
      <div className="min-w-0 h-full flex flex-col">
        <MessageViewHeader message={q.data ?? message} accountId={accountId} />
        <ReplyActions key={msgId} accountId={accountId} message={message} />

        {/* wide email HTML scrolls here, so the header stays put */}
        <div className="p-4 pt-4 flex-1 min-h-0 overflow-auto">
          {msgId === null ? null : q.isPending ? (
            <p className="text-sm text-muted-foreground">Loading…</p>
          ) : q.isError ? (
            <div role="alert" className="flex items-center gap-2 text-sm text-destructive">
              Failed to load message
              <Button variant="outline" size="xs" className="rounded-none text-foreground" onClick={() => void q.refetch()}>
                Try again
              </Button>
            </div>
          ) : body === null ? (
            // a skeleton row is listed but not hydrated yet, it has no date. not an error
            <p className="text-sm text-muted-foreground">
              {q.data.internal_date === null
                ? "This message is not downloaded yet. Sync the account to get it."
                : "This message has no text."}
            </p>
          ) : body.mime_type === "text/html" ? (
            <EmailBodyFrame key={msgId} html={body.body} from={(q.data ?? message).from_addr} />
          ) : (
            <div className="text-sm whitespace-pre-wrap wrap-anywhere">{body.body}</div>
          )}
        </div>
      </div>
    );
  });



const DevEmailHeader: React.FC<{ message: Message }> = ({ message }) => {
  return (<pre className="text-xs text-muted-foreground font-mono">
    {JSON.stringify(message, null, 2)}
  </pre >);
};
function ReplyActions({ accountId, message }: { accountId: string; message: Message }) {
  const messageId = message.provider_msg_id;
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // zero-height row: the pill straddles the header/body border
  return <div className="relative h-0 z-10">
    <div className="absolute left-1/2 -translate-x-1/2 -translate-y-1/2 flex flex-col items-center gap-1">
      <div className="flex rounded-full border border-border bg-background overflow-hidden">
        {(["Reply", "ReplyAll", "Forward"] as const).map((mode) => {
          const Icon = { Reply, ReplyAll, Forward }[mode];
          const label = mode === "ReplyAll" ? "Reply all" : mode;
          return <Button key={mode} className="rounded-none" variant="ghost" size="icon-sm" aria-label={label} title={label} disabled={busy || !messageId} onClick={() => { setBusy(true); setError(null); void useNavigationStore.getState().compose(accountId, mode, messageId).catch((e) => setError(emailError(e))).finally(() => setBusy(false)); }}><Icon /></Button>;
        })}
        <Button className="rounded-none text-ai" variant="ghost" size="sm" aria-label="Ask about this mail" title="Ask about this mail" disabled={!messageId} onClick={() => mentionMail(mentionOf(accountId, message))}><MessageSquarePlus />Ask</Button>
      </div>
      {error && <p role="alert" className="text-sm text-destructive bg-background px-2">{error}</p>}
    </div>
  </div>;
}
