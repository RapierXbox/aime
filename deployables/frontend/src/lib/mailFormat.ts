// MM:HH for recent messages, DD.MM.YY for older ones
export const formatDateHeader = (d: Date) =>
  Date.now() - d.getTime() < 864e5
    ? d.toLocaleTimeString("de-DE", { timeStyle: "short" })
    : d.toLocaleDateString("de-DE", { dateStyle: "short" });

// marks that turn the writing direction can make a subject read as something else
const DIRECTION_MARKS = /[\u{61c}\u{200e}\u{200f}\u{202a}-\u{202e}\u{2066}-\u{2069}]/gu;
export const cleanSubject = (subject: string) =>
  subject.replace(DIRECTION_MARKS, "");

// gmail sends snippets html escaped. a parsed document runs and loads nothing
export const decodeSnippet = (snippet: string) =>
  new DOMParser().parseFromString(snippet, "text/html").body.textContent ?? "";

// the Date header is whatever the sender wrote, the time gmail got it always works
export const sentDate = (header: string | null, received?: string | null) => {
  const sent = new Date(header ?? "");
  const date = Number.isNaN(sent.getTime())
    ? new Date(Number(received ?? NaN))
    : sent;
  return Number.isNaN(date.getTime()) ? null : date;
};

// "Name" <a@b> | Name <a@b> | a@b. a name that looks like an address is not
// trusted, the real address is shown instead
export const displayName = (addr: string) => {
  const name = addr
    .match(/^\s*"?(.*?)"?\s*<.*>\s*$/)?.[1]
    ?.replace(/\\(.)/g, "$1");
  if (!name?.includes("@")) return name || addr;
  return addr.match(/<([^<>]*)>\s*$/)?.[1] ?? addr;
};

// the address itself, never the display name in front of it
export const senderAddress = (addr: string) =>
  (addr.match(/<([^<>@\s]+@[^<>@\s]+)>\s*$/) ??
    addr.match(/^([^<>@\s,]+@[^<>@\s,]+)$/))?.[1].toLowerCase() ?? null;
