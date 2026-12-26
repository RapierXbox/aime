// Gmail API mock for the dev window, served by the Vite dev server under /__gmail.
//
// /__gmail/_...                      controls, see src/devtools/api.ts
// /__gmail/<person>/gmail/v1/...     Gmail API of that person's mailbox
//
// The mail set never changes. What the app gets to see follows from one number, the clock:
// mail dated after it does not exist yet. Moving it forward delivers mail through
// `history.list`. Moving it back expires the history, so the app has to sync in full.

import { randomBytes } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import type { IncomingMessage, ServerResponse } from "node:http";
import { homedir } from "node:os";
import path from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import type { Plugin } from "vite";
import type {
  Fault,
  MockPatch,
  MockState,
  TimelineEntry,
} from "../src/devtools/api.ts";
import {
  isInstalled,
  listPeople,
  loadMailbox,
  type Mail,
  type Mailbox,
} from "./enron.ts";
import { header, parseMime, snippet, splitMail } from "./mime.ts";

const DAY = 24 * 60 * 60 * 1000;
/** Mail that has already arrived when a mailbox is opened for the first time. */
const INITIAL_MAILS = 100;
/** A history id is `epoch * EPOCH + number of arrived mails`. */
const EPOCH = 1_000_000;
const SYSTEM_LABELS = [
  "INBOX",
  "SENT",
  "DRAFT",
  "STARRED",
  "TRASH",
  "SPAM",
  "UNREAD",
  "IMPORTANT",
];

type Draft = { id: string; messageId: string; threadId: string; raw: string };

/** Survives a restart, because the app's database does too. */
type Saved = {
  person: string | null;
  clock: number;
  /** goes up whenever old history ids stop being valid */
  epoch: number;
  drafts: Record<string, Draft[]>;
  /** mail sent from the app */
  sent: Record<string, Mail[]>;
};

class ApiError extends Error {
  status: number;
  reason: string;
  constructor(status: number, reason: string) {
    super(reason);
    this.status = status;
    this.reason = reason;
  }
}

const FAULTS: Partial<Record<Fault, [number, string]>> = {
  rateLimit: [429, "rateLimitExceeded"],
  serverError: [503, "backendError"],
  auth: [401, "authError"],
};

async function readBody(req: IncomingMessage): Promise<string> {
  const chunks: Buffer[] = [];
  for await (const chunk of req) chunks.push(chunk as Buffer);
  return Buffer.concat(chunks).toString("latin1");
}

const PACKET_BYTES = 1460;
/** Wait before a lost packet is sent again, doubles with every try. */
const RESEND_MS = 200;
/** The connection breaks when the same packet gets lost this often. */
const MAX_LOSSES = 4;
/** Request line and headers, only the size of the body is known. */
const HEADER_BYTES = 500;

const newId = () => randomBytes(8).toString("hex");

export function createGmailMock(dir: string) {
  const file = path.join(dir, "state.json");
  const saved: Saved = {
    ...{ person: null, clock: 0, epoch: 1, drafts: {}, sent: {} },
    ...(existsSync(file) &&
      (JSON.parse(readFileSync(file, "utf8")) as Partial<Saved>)),
  };
  const save = () => writeFileSync(file, JSON.stringify(saved));
  let fault: Fault = "none";
  let latencyMs = 0;
  let kbps = 0;
  let packetLoss = 0;
  /** when the line has moved everything sent so far */
  let lineFree = 0;

  const mailboxes = new Map<string, Promise<Mailbox>>();
  function open(person: string): Promise<Mailbox> {
    let mailbox = mailboxes.get(person);
    if (!mailbox) {
      mailbox = loadMailbox(dir, person).then((box) => {
        for (const mail of saved.sent[person] ?? []) insert(box, mail);
        return box;
      });
      mailbox.catch(() => mailboxes.delete(person)); // try again next time
      mailboxes.set(person, mailbox);
    }
    return mailbox;
  }

  /** number of mails that have arrived; `mails` is sorted by time */
  function arrived(mails: Mail[], clock = saved.clock): number {
    let [low, high] = [0, mails.length];
    while (low < high) {
      const mid = (low + high) >> 1;
      if (mails[mid].time <= clock) low = mid + 1;
      else high = mid;
    }
    return low;
  }

  function insert(box: Mailbox, mail: Mail) {
    box.mails.splice(arrived(box.mails, mail.time), 0, mail);
  }

  // --- controls

  async function state(): Promise<MockState> {
    const { person, clock } = saved;
    const installed = isInstalled(dir);
    const email = installed && person ? (await open(person)).email : null;
    const network = { fault, latencyMs, kbps, packetLoss };
    return { installed, person, email, clock, ...network };
  }

  async function patch(change: MockPatch) {
    fault = change.fault ?? fault;
    latencyMs = change.latencyMs ?? latencyMs;
    packetLoss = change.packetLoss ?? packetLoss;
    if (change.kbps !== undefined) {
      kbps = change.kbps;
      lineFree = 0;
    }
    if (change.expireHistory) saved.epoch++;
    if (change.clock !== undefined) {
      if (change.clock < saved.clock) saved.epoch++;
      saved.clock = change.clock;
    }
    if (change.person) {
      const { mails } = await open(change.person);
      saved.person = change.person;
      // Gmail lists no `messages` for an empty mailbox, so start with some
      if (arrived(mails) === 0)
        saved.clock = mails[Math.min(INITIAL_MAILS, mails.length) - 1].time;
    }
    save();
  }

  async function timeline(): Promise<TimelineEntry[]> {
    if (!saved.person) return [];
    const { mails } = await open(saved.person);
    return mails.map(({ id, time, from, subject, labels }) => ({
      ...{ id, time, from, subject },
      sent: labels.includes("SENT"),
    }));
  }

  // --- Gmail API

  const stub = ({ id, threadId }: Mail) => ({ id, threadId });

  function labelsOf(mail: Mail): string[] {
    // ponytail: the last day is unread at the time of the download, nothing marks it read later.
    // Send labelsRemoved through the history once the app can mark mail as read.
    const unread =
      mail.labels.includes("INBOX") && mail.time > saved.clock - DAY;
    return unread ? [...mail.labels, "UNREAD"] : mail.labels;
  }

  function message(
    id: string,
    threadId: string,
    labelIds: string[],
    raw: string,
  ) {
    const payload = parseMime(raw);
    return {
      ...{ id, threadId, labelIds, payload },
      snippet: snippet(payload),
      sizeEstimate: raw.length,
    };
  }

  /** the mail and the settings of an uploaded message */
  async function upload(req: IncomingMessage) {
    const boundary = /boundary="?([^";]+)/.exec(
      req.headers["content-type"] ?? "",
    )?.[1];
    const parts = (await readBody(req)).split(`--${boundary}`);
    if (!boundary || parts.length < 4) throw new ApiError(400, "badRequest");
    const [settings, mail] = [parts[1], parts[2]].map((part) =>
      splitMail(part.replace(/^\r?\n/, "")).body.replace(/\r?\n$/, ""),
    );
    const meta = JSON.parse(settings) as {
      id?: string;
      message?: { threadId?: string };
    };
    return { raw: mail, id: meta.id, threadId: meta.message?.threadId };
  }

  async function api(
    req: IncomingMessage,
    person: string,
    route: string,
    query: URLSearchParams,
  ) {
    const box = await open(person);
    const drafts = (saved.drafts[person] ??= []);
    const visible = box.mails.slice(0, arrived(box.mails));
    const historyId = String(saved.epoch * EPOCH + visible.length);
    const [resource, id] = route.split("/");
    const offset = Number(query.get("pageToken") ?? 0);
    const page = <T>(items: T[], size: number) => ({
      items: items.slice(offset, offset + size),
      nextPageToken:
        offset + size < items.length ? String(offset + size) : undefined,
    });

    switch (`${req.method} ${resource}${id ? "/*" : ""}`) {
      case "GET profile":
        return {
          emailAddress: box.email,
          messagesTotal: visible.length,
          historyId,
        };

      case "GET labels":
        return {
          labels: [
            ...SYSTEM_LABELS.map((name) => ({
              id: name,
              name,
              type: "system",
            })),
            ...box.userLabels.map((name) => ({ id: name, name, type: "user" })),
          ],
        };

      case "GET messages": {
        const labels = query.getAll("labelIds");
        const messageId = /rfc822msgid:(\S+)/.exec(query.get("q") ?? "")?.[1];
        const matches = visible.filter((mail) => {
          if (messageId && !mail.raw.includes(`<${messageId}>`)) return false;
          const has = labelsOf(mail);
          return labels.every((label) => has.includes(label));
        });
        const size = Math.min(Number(query.get("maxResults") ?? 100), 500);
        const { items, nextPageToken } = page(matches.reverse(), size);
        // like Gmail, leave out `messages` when there are none
        return {
          messages: items.length ? items.map(stub) : undefined,
          nextPageToken,
        };
      }

      case "GET messages/*": {
        const mail = visible.find((m) => m.id === id);
        if (!mail) throw new ApiError(404, "notFound");
        return {
          ...message(id, mail.threadId, labelsOf(mail), mail.raw),
          internalDate: String(mail.time),
          historyId,
        };
      }

      case "GET history": {
        const start = Number(query.get("startHistoryId"));
        const known = start - saved.epoch * EPOCH;
        if (!(known >= 0 && known <= visible.length))
          throw new ApiError(404, "notFound");
        const { items, nextPageToken } = page(visible.slice(known), 500);
        const history = items.map((mail, i) => ({
          id: String(start + offset + i + 1),
          messagesAdded: [
            { message: { ...stub(mail), labelIds: labelsOf(mail) } },
          ],
        }));
        return {
          history: history.length ? history : undefined,
          nextPageToken,
          historyId,
        };
      }

      case "GET drafts": {
        const { items, nextPageToken } = page(drafts, 500);
        return {
          drafts: items.map((d) => ({
            id: d.id,
            message: { id: d.messageId, threadId: d.threadId },
          })),
          nextPageToken,
        };
      }

      case "GET drafts/*": {
        const draft = drafts.find((d) => d.id === id);
        if (!draft) throw new ApiError(404, "notFound");
        return {
          id,
          message: message(
            draft.messageId,
            draft.threadId,
            ["DRAFT"],
            draft.raw,
          ),
        };
      }

      case "POST drafts":
      case "PUT drafts/*": {
        const { raw, threadId } = await upload(req);
        let draft = drafts.find((d) => d.id === id);
        if (id && !draft) throw new ApiError(404, "notFound");
        if (!draft) {
          draft = { id: `r${newId()}`, messageId: "", threadId: newId(), raw };
          drafts.push(draft);
        }
        // Gmail replaces the message of a draft on every update
        Object.assign(draft, {
          raw,
          messageId: newId(),
          threadId: threadId ?? draft.threadId,
        });
        save();
        return {
          id: draft.id,
          message: { id: draft.messageId, threadId: draft.threadId },
        };
      }

      case "POST drafts/*": {
        if (id !== "send") break;
        const sent = await upload(req);
        const { headers } = splitMail(sent.raw);
        const mail: Mail = {
          id: newId(),
          threadId: sent.threadId ?? newId(),
          time: saved.clock,
          labels: ["SENT"],
          from: box.email,
          subject: header(headers, "subject") ?? "",
          raw: sent.raw,
        };
        saved.drafts[person] = drafts.filter((d) => d.id !== sent.id);
        (saved.sent[person] ??= []).push(mail);
        insert(box, mail);
        save();
        return { ...stub(mail), labelIds: mail.labels };
      }

      case "DELETE drafts/*":
        if (!drafts.some((d) => d.id === id))
          throw new ApiError(404, "notFound");
        saved.drafts[person] = drafts.filter((d) => d.id !== id);
        save();
        return {};
    }
    throw new ApiError(501, `The mock does not support ${req.method} ${route}`);
  }

  // --- HTTP

  /**
   * Waits as long as `bytes` need on the simulated line. Works like TCP: a lost packet costs
   * time, and only repeated loss breaks the connection. Returns false in that case.
   */
  async function transfer(bytes: number): Promise<boolean> {
    let wait = 0;
    if (kbps) {
      // requests share the line, so this one starts after the others
      const now = Date.now();
      lineFree = Math.max(lineFree, now) + (bytes * 8) / kbps;
      wait = lineFree - now;
    }
    for (let sent = 0; sent < bytes; sent += PACKET_BYTES) {
      let losses = 0;
      while (Math.random() * 100 < packetLoss) {
        wait += RESEND_MS * 2 ** losses;
        if (++losses === MAX_LOSSES) {
          await sleep(wait);
          return false;
        }
      }
    }
    if (wait) await sleep(wait);
    return true;
  }

  /** Handles every request below /__gmail; `req.url` comes without that prefix. */
  return async function handle(req: IncomingMessage, res: ServerResponse) {
    const url = new URL(req.url ?? "", "http://mock");
    const send = (status: number, body: unknown) => {
      res.writeHead(status, { "Content-Type": "application/json" });
      res.end(JSON.stringify(body));
    };
    try {
      if (url.pathname === "/_people") return send(200, await listPeople(dir));
      if (url.pathname === "/_timeline") return send(200, await timeline());
      if (url.pathname === "/_state") {
        if (req.method === "POST")
          await patch(JSON.parse(await readBody(req)) as MockPatch);
        return send(200, await state());
      }
    } catch (error) {
      res
        .writeHead(500)
        .end(error instanceof Error ? error.message : String(error));
      return;
    }

    if (latencyMs) await sleep(latencyMs);
    const uploaded = Number(req.headers["content-length"] ?? 0);
    if (fault === "offline" || !(await transfer(HEADER_BYTES + uploaded)))
      return void req.socket.destroy();

    let status = 200;
    let body: unknown;
    try {
      const failure = FAULTS[fault];
      if (failure) throw new ApiError(...failure);
      const match =
        /^\/([\w-]+)\/(?:upload\/)?gmail\/v1\/users\/me\/(.+)$/.exec(
          url.pathname,
        );
      if (!match) throw new ApiError(404, "notFound");
      body = await api(req, match[1], match[2], url.searchParams);
    } catch (error) {
      const failed =
        error instanceof ApiError ? error : new ApiError(500, String(error));
      const { reason } = failed;
      status = failed.status;
      if (status >= 500 && fault === "none")
        console.error("[gmail mock]", error);
      body = { error: { code: status, message: reason, errors: [{ reason }] } };
    }
    // ponytail: a lost answer never starts, an answer cut off halfway is not simulated
    if (await transfer(HEADER_BYTES + JSON.stringify(body).length))
      send(status, body);
    else req.socket.destroy();
  };
}

/** Where `task dev:mock:download-mails` puts the mail set; shared by all worktrees. */
const enronDir =
  process.env.AIME_ENRON_DIR ?? path.join(homedir(), ".cache", "aime-enron");

/** Serves the mock with `task dev:mock` only. It is not part of any build. */
export function gmailMock(): Plugin {
  return {
    name: "aime-gmail-mock",
    apply: (_, { command, mode }) => command === "serve" && mode === "mock",
    configureServer(server) {
      const handle = createGmailMock(enronDir);
      server.middlewares.use("/__gmail", (req, res) => void handle(req, res));
    },
  };
}
