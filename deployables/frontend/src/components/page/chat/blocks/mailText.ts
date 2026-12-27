import type { MailRef } from "@/bindings";
import { cleanSubject, displayName, formatDateHeader } from "@/lib/mailFormat";

export const subjectOf = (mail: MailRef) =>
  cleanSubject(mail.subject ?? "") || "(No subject)";
export const senderOf = (mail: MailRef) => displayName(mail.from ?? "");
export const dateOf = (mail: MailRef) =>
  mail.date === null ? "" : formatDateHeader(new Date(mail.date));
