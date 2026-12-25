// MM:HH for recent messages, DD.MM.YY for older ones
export const formatDateHeader = (d: Date) =>
  Date.now() - d.getTime() < 864e5
    ? d.toLocaleTimeString("de-DE", { timeStyle: "short" })
    : d.toLocaleDateString("de-DE", { dateStyle: "short" });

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
