import { commands } from "@/bindings";
import { Button } from "@/components/ui/button";

/** Shown while the app waits for a passkey, which is asked for in the browser */
export default function BrowserWait() {
  return (
    <div className="flex items-center gap-3">
      <p role="status" className="text-sm">
        Continue in your browser.
      </p>
      <Button
        type="button"
        variant="ghost"
        size="sm"
        onClick={() => void commands.aimeCancelPasskey()}
      >
        Cancel
      </Button>
    </div>
  );
}
