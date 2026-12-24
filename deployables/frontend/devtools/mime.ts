// Turns an RFC 822 mail into the `payload` of a Gmail API message.

export type Header = { name: string; value: string };
export type MessagePart = {
  mimeType: string;
  filename: string;
  headers: Header[];
  body: { size: number; data?: string };
  parts?: MessagePart[];
};

export const header = (headers: Header[], name: string) =>
  headers.find((h) => h.name.toLowerCase() === name)?.value;

/** `raw` holds one char per byte (latin1), so splitting it never damages a body. */
export function splitMail(raw: string): { headers: Header[]; body: string } {
  const gap = /\r?\n\r?\n/.exec(raw);
  const head = gap ? raw.slice(0, gap.index) : raw;
  const headers = head
    .replace(/\r?\n[ \t]+/g, " ") // folded lines
    .split(/\r?\n/)
    .flatMap((line) => {
      const colon = line.indexOf(":");
      if (colon < 1) return [];
      return [
        { name: line.slice(0, colon), value: line.slice(colon + 1).trim() },
      ];
    });
  return { headers, body: gap ? raw.slice(gap.index + gap[0].length) : "" };
}

function decodeBody(headers: Header[], type: string, body: string): Buffer {
  const encoding = header(headers, "content-transfer-encoding")?.toLowerCase();
  let bytes = Buffer.from(body, "latin1");
  if (encoding === "base64") bytes = Buffer.from(body, "base64");
  if (encoding === "quoted-printable")
    bytes = Buffer.from(
      body
        .replace(/=[ \t]*\r?\n/g, "")
        .replace(/=([0-9A-F]{2})/gi, (_, hex: string) =>
          String.fromCharCode(parseInt(hex, 16)),
        ),
      "latin1",
    );
  // Enron mail claims us-ascii, but contains Windows characters
  if (/charset="?utf-8/i.test(type)) return bytes;
  return Buffer.from(new TextDecoder("windows-1252").decode(bytes));
}

export function parseMime(raw: string): MessagePart {
  const { headers, body } = splitMail(raw);
  const type = header(headers, "content-type") ?? "text/plain";
  const mimeType = type.split(";")[0].trim().toLowerCase();
  const boundary = /boundary="?([^";]+)/i.exec(type)?.[1];

  if (mimeType.startsWith("multipart/") && boundary) {
    const parts = body
      .split(`--${boundary}`)
      .slice(1, -1) // preamble and closing "--"
      .map((part) =>
        parseMime(part.replace(/^\r?\n/, "").replace(/\r?\n$/, "")),
      );
    return { mimeType, filename: "", headers, body: { size: 0 }, parts };
  }

  const bytes = decodeBody(headers, type, body);
  // Gmail uses padded base64url
  const data = bytes
    .toString("base64")
    .replaceAll("+", "-")
    .replaceAll("/", "_");
  return {
    mimeType,
    filename: "",
    headers,
    body: { size: bytes.length, data },
  };
}

/** Body text for the snippet, the way Gmail shows it. */
export function snippet(part: MessagePart): string {
  const plain = (p: MessagePart): string =>
    p.mimeType === "text/plain"
      ? Buffer.from(p.body.data ?? "", "base64url").toString()
      : ((p.parts ?? []).map(plain).find(Boolean) ?? "");
  return plain(part).replace(/\s+/g, " ").trim().slice(0, 200);
}
