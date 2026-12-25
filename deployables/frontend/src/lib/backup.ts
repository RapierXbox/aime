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

export const formatSize = (bytes: number) =>
  bytes < 1e9 ? megabytes.format(bytes / 1e6) : gigabytes.format(bytes / 1e9);
