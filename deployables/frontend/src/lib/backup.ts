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

const megabytes = new Intl.NumberFormat(undefined, {
  style: "unit",
  unit: "megabyte",
  maximumFractionDigits: 1,
});

export const formatSize = (bytes: number) => megabytes.format(bytes / 1e6);
