import { aimeErrorMessage } from "@/lib/aime";

/** Why a call to the aime server failed, nothing if it did not */
export default function AimeErrorText({
  error,
  waitSecs,
  wrongPassword,
}: {
  error: unknown;
  waitSecs?: number;
  /** other wording for a form where the email can be wrong too */
  wrongPassword?: string;
}) {
  if (!error) return null;
  return (
    <p role="alert" className="text-sm text-destructive">
      {aimeErrorMessage(error, waitSecs, wrongPassword)}
    </p>
  );
}
