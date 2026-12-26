// @vitest-environment node
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterAll, beforeAll, expect, test } from "vitest";
import { createGmailMock } from "./gmailMock.ts";

const dir = mkdtempSync(path.join(tmpdir(), "aime-mock-"));
let server: Server;
let base: string;

function mail(
  file: string,
  date: string,
  from: string,
  subject: string,
  body = "Hi",
) {
  const target = path.join(dir, "maildir/doe-j", file);
  mkdirSync(path.dirname(target), { recursive: true });
  const head = `Date: ${date}\r\nFrom: ${from}\r\nTo: john.doe@enron.com\r\nSubject: ${subject}`;
  const type =
    "Content-Type: text/plain; charset=us-ascii\r\nX-From: Roe, Jane";
  writeFileSync(
    target,
    Buffer.from(`${head}\r\n${type}\r\n\r\n${body}`, "latin1"),
  );
}

const time = (day: number) => Date.UTC(2001, 0, day);
const date = (day: number) => new Date(time(day)).toUTCString();

type Json = Record<string, any>; // eslint-disable-line @typescript-eslint/no-explicit-any
const get = async (url: string, init?: RequestInit) => {
  const res = await fetch(base + url, init);
  return { status: res.status, body: (await res.json()) as Json };
};
const gmail = (route: string, init?: RequestInit) =>
  get(`/doe-j/gmail/v1/users/me/${route}`, init);
const patch = (change: object) =>
  get("/_state", { method: "POST", body: JSON.stringify(change) });

beforeAll(async () => {
  mail("inbox/1.", date(1), "jane@enron.com", "Plan", "caf\xe9");
  mail("all_documents/7.", date(1), "jane@enron.com", "Plan", "caf\xe9"); // a copy
  mail("sent/1.", date(2), "john.doe@enron.com", "Re: Plan");
  mail("deleted_items/1.", date(3), "spam@example.com", "Offer");
  mail("projects/1.", date(4), "jane@enron.com", "Budget");
  mail(
    "inbox/2.",
    "Mon, 31 Dec 1979 16:00:00 -0800",
    "jane@enron.com",
    "Broken date",
  );
  execFileSync("tar", ["-czf", "enron.tar.gz", "maildir"], { cwd: dir });
  rmSync(path.join(dir, "maildir"), { recursive: true });

  const handle = createGmailMock(dir);
  server = createServer((req, res) => void handle(req, res)).listen(
    0,
    "127.0.0.1",
  );
  await new Promise((resolve) => server.once("listening", resolve));
  base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  await patch({ person: "doe-j", clock: time(2) });
});

afterAll(() => {
  server.close();
  rmSync(dir, { recursive: true, force: true });
});

test("mail arrives with the clock and going back expires the history", async () => {
  expect((await get("/_state")).body.email).toBe("john.doe@enron.com");
  const { body: list } = await gmail("messages");
  expect(list.messages).toHaveLength(2);
  const { historyId } = (await gmail("profile")).body;

  await patch({ clock: time(4) });
  const { body } = await gmail(`history?startHistoryId=${historyId}`);
  const added = body.history.map(
    (h: Json) => h.messagesAdded[0].message.labelIds,
  );
  expect(added).toEqual([
    ["INBOX", "deleted_items"],
    ["INBOX", "projects", "UNREAD"],
  ]);
  expect(
    (await gmail(`history?startHistoryId=${body.historyId}`)).body.history,
  ).toBeUndefined();

  await patch({ clock: time(2) });
  expect((await gmail(`history?startHistoryId=${body.historyId}`)).status).toBe(
    404,
  );
});

test("messages have the sender's name, a decoded body and a shared thread", async () => {
  const [reply, first] = (await gmail("messages")).body.messages;
  expect(reply.threadId).toBe(first.threadId);
  const { body } = await gmail(`messages/${first.id}`);
  const from = body.payload.headers.find((h: Json) => h.name === "From");
  expect(from.value).toBe("Jane Roe <jane@enron.com>");
  expect(body.snippet).toBe("café");
  expect(body.payload.body.data.length % 4).toBe(0); // the Rust client requires padding
});

test("a draft can be created, sent and found again", async () => {
  const upload = (
    route: string,
    method: string,
    meta: object,
    text: string,
  ) => {
    const raw = `Subject: New\r\nMessage-ID: <op@aime.local>\r\nContent-Type: multipart/alternative; boundary="b"\r\n\r\n--b\r\nContent-Type: text/plain; charset="utf-8"\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n${text}\r\n--b\r\nContent-Type: text/html; charset="utf-8"\r\n\r\n<p>x</p>\r\n--b--\r\n`;
    return get(`/doe-j/upload/gmail/v1/users/me/${route}`, {
      method,
      headers: { "Content-Type": "multipart/related;boundary=X" },
      body: `\r\n--X\r\ncontent-type: application/json\r\n\r\n${JSON.stringify(meta)}\r\n--X\r\ncontent-type: message/rfc822\r\n\r\n${raw}\r\n--X--\r\n`,
    });
  };
  const { id } = (await upload("drafts", "POST", {}, "Gr=C3=BC=C3=9Fe")).body;
  const draft = (await gmail(`drafts/${id}`)).body.message;
  expect(draft.snippet).toBe("Grüße");
  expect(draft.payload.parts.map((p: Json) => p.mimeType)).toEqual([
    "text/plain",
    "text/html",
  ]);

  const sent = (await upload("drafts/send", "POST", { id }, "x")).body;
  expect((await gmail("drafts")).body.drafts).toEqual([]);
  const found = await gmail("messages?q=in:sent%20rfc822msgid:op@aime.local");
  expect(found.body.messages.map((m: Json) => m.id)).toEqual([sent.id]);
});

test("faults hit Gmail requests, but not the controls", async () => {
  await patch({ fault: "rateLimit" });
  const { status, body } = await gmail("profile");
  expect([status, body.error.errors[0].reason]).toEqual([
    429,
    "rateLimitExceeded",
  ]);
  await patch({ fault: "offline" });
  await expect(gmail("profile")).rejects.toThrow();
  expect((await patch({ fault: "none" })).status).toBe(200);
  expect((await gmail("profile")).status).toBe(200);
});

test("parallel requests share a slow line", async () => {
  await patch({ kbps: 100 });
  const start = performance.now();
  await Promise.all([gmail("profile"), gmail("profile"), gmail("profile")]);
  // 3 requests and 3 answers of at least 500 bytes are 24 kbit
  expect(performance.now() - start).toBeGreaterThan(230);
  await patch({ kbps: 0 });
});

test("repeated packet loss breaks the connection", async () => {
  await patch({ packetLoss: 100 });
  await expect(gmail("profile")).rejects.toThrow();
  expect((await patch({ packetLoss: 0 })).body.packetLoss).toBe(0);
  expect((await gmail("profile")).status).toBe(200);
});
