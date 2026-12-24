// Reads mailboxes out of the Enron mail set (https://www.cs.cmu.edu/~enron/).
// The archive stays packed. Only the mailbox of a chosen person is extracted.

import { execFile, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import {
  mkdir,
  readdir,
  readFile,
  rename,
  rm,
  writeFile,
} from "node:fs/promises";
import path from "node:path";
import { createInterface } from "node:readline";
import { promisify } from "node:util";
import type { Person } from "../src/devtools/api.ts";
import { header, splitMail } from "./mime.ts";

export type Mail = {
  id: string;
  threadId: string;
  time: number;
  labels: string[];
  from: string;
  subject: string;
  /** the mail as sent, one char per byte */
  raw: string;
};

export type Mailbox = {
  email: string;
  /** oldest first */
  mails: Mail[];
  userLabels: string[];
};

const archive = (dir: string) => path.join(dir, "enron.tar.gz");
export const isInstalled = (dir: string) => existsSync(archive(dir));

/** Everyone in the set. The first call reads the whole archive, which takes a few seconds. */
export async function listPeople(dir: string): Promise<Person[]> {
  const cache = path.join(dir, "people.json");
  if (existsSync(cache))
    return JSON.parse(await readFile(cache, "utf8")) as Person[];

  const files = new Map<string, number>();
  const tar = spawn("tar", ["-tzf", archive(dir)]);
  const exit = new Promise<number | null>((resolve, reject) => {
    tar.on("close", resolve);
    tar.on("error", reject);
  });
  for await (const line of createInterface({ input: tar.stdout })) {
    const [, person, ...rest] = line.split("/");
    if (person && rest.at(-1)) files.set(person, (files.get(person) ?? 0) + 1);
  }
  if ((await exit) !== 0) throw new Error("The Enron archive is damaged.");

  const people = [...files].map(([name, files]) => ({ name, files }));
  people.sort((a, b) => a.name.localeCompare(b.name));
  await writeFile(cache, JSON.stringify(people));
  return people;
}

async function extract(dir: string, person: string): Promise<string> {
  const target = path.join(dir, "maildir", person);
  if (existsSync(target)) return target;
  // unpack next to it and rename, so an interrupted run leaves no partial mailbox
  const tmp = path.join(dir, `tmp-${person}`);
  await rm(tmp, { recursive: true, force: true });
  await mkdir(tmp, { recursive: true });
  await mkdir(path.dirname(target), { recursive: true });
  await promisify(execFile)("tar", [
    ...["-xzf", archive(dir), "-C", tmp],
    `maildir/${person}`,
  ]);
  await rename(path.join(tmp, "maildir", person), target);
  await rm(tmp, { recursive: true, force: true });
  return target;
}

// Outlook data and unsent mail
const SKIPPED = /^(calendar|contacts|tasks|notes|journal|to_do|drafts|outbox)$/;
const SENT = /^(sent|sent_items|_sent_mail|_sent)$/;
// copies of mail that is also in other folders, and folders that say nothing about it
const GENERIC = /^(inbox|all_documents|discussion_threads|notes_inbox)$/;
// a few mails are dated 1979; the year 0001 is read as 2001, which fits those mails
const FIRST = Date.UTC(1997, 0);
const LAST = Date.UTC(2003, 0);

const hash = (text: string) =>
  createHash("sha1").update(text).digest("hex").slice(0, 16);

/** `X-From` has the name that the address in `From` lacks, e.g. `Allen, Phillip K.`. */
function sender(address: string, xFrom = ""): string {
  const name = xFrom
    .replace(/<.*/, "")
    .replace(/["']/g, "")
    .trim()
    .replace(/^([^,]+), *(.+)$/, "$2 $1");
  return /^[\w .-]+$/.test(name) ? `${name} <${address}>` : address;
}

function mostCommon(values: string[]): string | undefined {
  const counts = new Map<string, number>();
  for (const v of values) counts.set(v, (counts.get(v) ?? 0) + 1);
  return [...counts].sort((a, b) => b[1] - a[1])[0]?.[0];
}

export async function loadMailbox(
  dir: string,
  person: string,
): Promise<Mailbox> {
  const known = await listPeople(dir);
  if (!known.some((p) => p.name === person))
    throw new Error(`"${person}" is not in the Enron mail set.`);
  const root = await extract(dir, person);

  const entries = await readdir(root, { recursive: true, withFileTypes: true });
  const files = entries.flatMap((entry) => {
    const file = path.join(entry.parentPath, entry.name);
    const folder = path.relative(root, file).split(path.sep)[0];
    return entry.isFile() && !SKIPPED.test(folder) ? [{ file, folder }] : [];
  });

  // The same mail is often filed in several folders. Each copy has its own Message-ID.
  const found = new Map<
    string,
    Omit<Mail, "labels"> & { folders: Set<string> }
  >();
  const sentFrom: string[] = [];
  const receivedBy: string[] = [];
  const read = async ({ file, folder }: (typeof files)[number]) => {
    const raw = await readFile(file, "latin1");
    const { headers } = splitMail(raw);
    const time = Date.parse(header(headers, "date") ?? "");
    const address = header(headers, "from");
    if (!address || !(time >= FIRST && time < LAST)) return;
    if (SENT.test(folder)) sentFrom.push(address);
    receivedBy.push(
      ...(header(headers, "to") ?? "").split(/, */).filter(Boolean),
    );

    const subject = header(headers, "subject") ?? "";
    const id = hash([time, address, subject].join("\n"));
    const known = found.get(id);
    if (known) {
      known.folders.add(folder);
      return;
    }
    // ponytail: threads by subject, the set has no References headers
    const topic = subject.replace(/^((re|fw|fwd):\s*)+/i, "").toLowerCase();
    const from = sender(address, header(headers, "x-from"));
    found.set(id, {
      ...{ id, time, subject, from },
      threadId: topic ? hash(topic) : id,
      raw: raw.replace(/^From: .*$/m, () => `From: ${from}`),
      folders: new Set([folder]),
    });
  };
  for (let i = 0; i < files.length; i += 64)
    await Promise.all(files.slice(i, i + 64).map(read));

  const email = mostCommon(sentFrom) ?? mostCommon(receivedBy);
  if (!email) throw new Error(`"${person}" has no usable mail.`);

  const userLabels = new Set<string>();
  const mails = [...found.values()].map(({ folders, ...mail }) => {
    const names = [...folders];
    const sent = names.some((f) => SENT.test(f)) || mail.from.includes(email);
    // Received mail always lands in the inbox, it was filed or deleted later.
    // The folder stays visible as a label, `deleted_items` included.
    const labels = [sent ? "SENT" : "INBOX"];
    for (const name of names) {
      if (GENERIC.test(name) || SENT.test(name)) continue;
      userLabels.add(name);
      labels.push(name);
    }
    return { ...mail, labels };
  });
  mails.sort((a, b) => a.time - b.time || a.id.localeCompare(b.id));
  return { email, mails, userLabels: [...userLabels].sort() };
}
