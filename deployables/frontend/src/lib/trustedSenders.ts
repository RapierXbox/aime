import { create } from "zustand";
import { persist } from "zustand/middleware";

// exact addresses, lower case
// ponytail: per device
export const useTrustedSenders = create<{
  entries: string[];
  trust: (entry: string) => void;
  untrust: (entry: string) => void;
}>()(
  persist(
    (set) => ({
      entries: [],
      trust: (entry) =>
        set(({ entries }) => ({ entries: [...new Set([...entries, entry])] })),
      untrust: (entry) =>
        set(({ entries }) => ({ entries: entries.filter((e) => e !== entry) })),
    }),
    { name: "trusted-senders" },
  ),
);

const domainOf = (address: string) => address.slice(address.indexOf("@") + 1);

/** for the settings list: domains and their addresses, both sorted */
export const byDomain = (addresses: string[]): [string, string[]][] =>
  [...new Set(addresses.map(domainOf))]
    .sort()
    .map((domain) => [domain, addresses.filter((a) => domainOf(a) === domain).sort()]);
