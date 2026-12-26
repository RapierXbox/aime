import { useQuery } from "@tanstack/react-query";
import { commands } from "@/bindings";
import { unwrap } from "./drafts";
import { qk } from "./queryKeys";

/** Kept up to date by the events that AimeSession listens to */
export const useBackupStatus = () =>
  useQuery({
    queryKey: qk.backup,
    queryFn: () => unwrap(commands.backupStatus()),
    networkMode: "always",
  });

export const formatUnixTime = (seconds: number) =>
  new Date(seconds * 1000).toLocaleString();

const inUnit = (unit: string) =>
  new Intl.NumberFormat(undefined, {
    style: "unit",
    unit,
    maximumFractionDigits: 1,
  });
const megabytes = inUnit("megabyte");
const gigabytes = inUnit("gigabyte");

// counted in 1024 like the limit of the server, its 5 GiB are "5 GB" in its errors and the readme
export const formatSize = (bytes: number) =>
  bytes < 2 ** 30
    ? megabytes.format(bytes / 2 ** 20)
    : gigabytes.format(bytes / 2 ** 30);
