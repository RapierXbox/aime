import { useState } from "react";
import { Check, Copy, X } from "lucide-react";
import { Button } from "@/components/ui/button";

const LABELS = { idle: "Copy", copied: "Copied", failed: "Could not copy" };

export default function CopyButton({ text }: { text: string }) {
  const [state, setState] = useState<keyof typeof LABELS>("idle");
  const Icon = { idle: Copy, copied: Check, failed: X }[state];
  const show = (next: typeof state) => {
    setState(next);
    setTimeout(() => setState("idle"), 2000);
  };
  return (
    <Button
      variant="ghost"
      size="xs"
      className="rounded-none text-muted-foreground"
      onClick={() =>
        void navigator.clipboard.writeText(text).then(
          () => show("copied"),
          () => show("failed"),
        )
      }
    >
      <Icon aria-hidden />
      <span aria-live="polite">{LABELS[state]}</span>
    </Button>
  );
}
