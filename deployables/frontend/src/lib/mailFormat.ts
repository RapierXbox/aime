// MM:HH for recent messages, DD.MM.YY for older ones
export const formatDateHeader = (d: Date) =>
  Date.now() - d.getTime() < 864e5
    ? d.toLocaleTimeString("de-DE", { timeStyle: "short" })
    : d.toLocaleDateString("de-DE", { dateStyle: "short" });

// "Name" <a@b> | Name <a@b> | a@b
export const displayName = (addr: string) =>
  addr.match(/^\s*"?(.*?)"?\s*<.*>\s*$/)?.[1] || addr;
