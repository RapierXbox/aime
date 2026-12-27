// tanstack query key factory
export const qk = {
  drafts: (accountId: string) => ["drafts", accountId] as const,
  draft: (accountId: string, id: string) => ["draft", accountId, id] as const,
  accounts: ["accounts"] as const,
  inbox: (inboxId: string, accountId: string) =>
    ["inbox", accountId, inboxId] as const,
  message: (accountId: string, msgId: string) =>
    ["message", accountId, msgId] as const,
  aime: ["aime"] as const,
  aimeAccount: ["aime", "account"] as const,
  aimeUsage: ["aime", "usage"] as const,
  aimePasskeysOffered: ["aime", "passkeysOffered"] as const,
  aimePasskeys: ["aime", "passkeys"] as const,
  aimeDevices: ["aime", "devices"] as const,
  aimeBackups: ["aime", "backups"] as const,
  aimeSearch: (query: string) => ["aime", "search", query] as const,
  searchIndex: ["searchIndex"] as const,
  backup: ["backup"] as const,
  aiProviders: ["ai", "providers"] as const,
  aiSettings: ["ai", "settings"] as const,
  aiModels: (provider: string) => ["ai", "models", provider] as const,
} as const;
