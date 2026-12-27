import { aiErrorMessage } from "@/lib/models";

/** Why something with a model did not work, nothing if it did */
export default function AiErrorText({ error }: { error: unknown }) {
  if (!error) return null;
  return (
    <p role="alert" className="text-xs text-destructive">
      {aiErrorMessage(error)}
    </p>
  );
}
