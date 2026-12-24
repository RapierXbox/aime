import { Component, type ReactNode } from "react";
import { Button } from "@/components/ui/button";
import { flushAllDrafts } from "@/lib/DraftStore";

async function reload() {
  // unsaved draft edits are still in memory, save what can be saved
  await flushAllDrafts().catch(() => {});
  // what was open may be what crashed, so start on an empty view
  localStorage.removeItem("nav-storage");
  window.location.reload();
}

/** Without this a render error leaves a blank window */
export default class ErrorBoundary extends Component<
  { children: ReactNode },
  { error: Error | null }
> {
  state: { error: Error | null } = { error: null };

  static getDerivedStateFromError(error: unknown) {
    return { error: error instanceof Error ? error : new Error(String(error)) };
  }

  render() {
    const { error } = this.state;
    if (!error) return this.props.children;
    return (
      <div
        role="alert"
        className="flex h-svh w-full flex-col items-center justify-center gap-3 p-8 text-center"
      >
        <h1 className="font-heading text-2xl">Something went wrong</h1>
        <p className="max-w-md text-sm text-muted-foreground">
          Your mail is safe on this device. Reload to continue.
        </p>
        <code className="max-w-md break-words bg-muted p-2 text-xs select-all">
          {error.message}
        </code>
        <Button onClick={() => void reload()}>Reload</Button>
      </div>
    );
  }
}
