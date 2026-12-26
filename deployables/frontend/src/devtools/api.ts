// Contract between the dev window and the Gmail mock in `devtools/`.

/** What Gmail answers instead of the real response. */
export type Fault = "none" | "offline" | "rateLimit" | "serverError" | "auth";

export type MockState = {
  /** false until `task dev:mock:download-mails` has downloaded the mail set */
  installed: boolean;
  /** folder name of the person whose mailbox is served, e.g. "allen-p" */
  person: string | null;
  /** address of that person */
  email: string | null;
  /** simulated time in ms; mail after it has not arrived yet */
  clock: number;
  fault: Fault;
  latencyMs: number;
  /** speed of the line in kbit/s, shared by all requests; 0 is unlimited */
  kbps: number;
  /** how many of 100 packets get lost */
  packetLoss: number;
};

export type MockPatch = Partial<
  Pick<
    MockState,
    "person" | "clock" | "fault" | "latencyMs" | "kbps" | "packetLoss"
  >
> & {
  /** makes Gmail forget its history, which forces the app into a full sync */
  expireHistory?: true;
};

export type Person = { name: string; files: number };

export type TimelineEntry = {
  id: string;
  time: number;
  from: string;
  subject: string;
  sent: boolean;
};

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(`/__gmail/_${path}`, init);
  if (!res.ok) throw new Error(await res.text());
  return (await res.json()) as T;
}

export const mock = {
  state: () => request<MockState>("state"),
  patch: (patch: MockPatch) =>
    request<MockState>("state", {
      method: "POST",
      body: JSON.stringify(patch),
    }),
  people: () => request<Person[]>("people"),
  /** every mail of the current person, oldest first, including future ones */
  timeline: () => request<TimelineEntry[]>("timeline"),
};
