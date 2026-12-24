import type { ReactNode } from "react";
import AimeLogin from "@/components/page/AimeLogin";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { useAuthStore } from "@/lib/AuthStore";

/** Shows its content when logged in to aime and the login otherwise */
export default function AimeGate({ children }: { children: ReactNode }) {
  const status = useAuthStore((state) => state.status);
  const notice = useAuthStore((state) => state.notice);
  const restore = useAuthStore((state) => state.restore);

  switch (status) {
    case "loading":
      return <Skeleton className="h-16 w-full" />;
    case "unavailable":
      return (
        <div role="alert" className="flex items-center gap-3 text-sm">
          <span className="text-destructive">{notice}</span>
          <Button variant="outline" size="sm" onClick={() => void restore()}>
            Retry
          </Button>
        </div>
      );
    case "loggedOut":
      return <AimeLogin />;
    case "loggedIn":
      return children;
  }
}
