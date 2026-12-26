import { useState } from "react";
import { Button } from "@/components/ui/button";

/** A destructive action that asks once more, in place, before it runs */
export default function ConfirmButton({
  label,
  question,
  disabled,
  onConfirm,
}: {
  label: string;
  question: string;
  disabled?: boolean;
  onConfirm: () => void;
}) {
  const [asking, setAsking] = useState(false);

  if (!asking)
    return (
      <Button
        variant="destructive"
        size="sm"
        disabled={disabled}
        onClick={() => setAsking(true)}
      >
        {label}
      </Button>
    );

  return (
    <div className="flex items-center gap-2">
      <span className="text-sm">{question}</span>
      <Button
        variant="destructive"
        size="sm"
        disabled={disabled}
        onClick={() => {
          setAsking(false);
          onConfirm();
        }}
      >
        {label}
      </Button>
      <Button variant="ghost" size="sm" onClick={() => setAsking(false)}>
        Cancel
      </Button>
    </div>
  );
}
