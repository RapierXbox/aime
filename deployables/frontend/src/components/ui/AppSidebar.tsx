import * as React from "react";
import { SidebarUser } from "@/components/SidebarUser";
import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarGroup,
  SidebarHeader,
  SidebarMenu,
  SidebarRail,
} from "@/components/ui/sidebar";
import { Separator } from "@/components/ui/separator";
import { useQuery } from "@tanstack/react-query";
import { commands } from "@/bindings";
import SidebarEmailInbox from "@/components/page/inbox/SidebarEmailInbox";
import { qk } from "@/lib/queryKeys";
import { Button } from "@/components/ui/button";
import { useNavigationStore } from "@/lib/NavigationStore";

export function AppSidebar({ ...props }: React.ComponentProps<typeof Sidebar>) {
  const email_accs = useQuery({
    queryKey: qk.accounts,
    queryFn: () =>
      commands.emailListAccounts().then((it) => {
        if (it.status === "error") throw it.error;
        return it.data;
      }),
  });

  return (
    <Sidebar {...props}>
      <SidebarHeader className="flex">
        <span className=" flex-1 font-heading text-2xl text-right select-none text-foreground">
          AiMe
        </span>
      </SidebarHeader>
      <SidebarContent>
        <SidebarGroup>
          <SidebarMenu>
            {email_accs.data?.map((it) => (
              <SidebarEmailInbox acc={it} key={it.id} />
            ))}
          </SidebarMenu>
          <AccountsStatus
            pending={email_accs.isPending}
            failed={email_accs.isError}
            empty={email_accs.data?.length === 0}
            onRetry={() => void email_accs.refetch()}
          />
        </SidebarGroup>
      </SidebarContent>
      <Separator />
      <SidebarFooter>
        <SidebarUser />
      </SidebarFooter>
      <SidebarRail />
    </Sidebar>
  );
}

// without accounts the sidebar would just be blank
function AccountsStatus({
  pending,
  failed,
  empty,
  onRetry,
}: {
  pending: boolean;
  failed: boolean;
  empty: boolean;
  onRetry: () => void;
}) {
  const openSettings = useNavigationStore((s) => s.openSettings);
  if (pending)
    return <p role="status" className="px-2 text-xs text-muted-foreground">Loading accounts…</p>;
  if (failed)
    return (
      <div role="alert" className="flex flex-col items-start gap-2 px-2 text-xs text-destructive">
        Could not load your mail accounts
        <Button variant="outline" size="xs" className="rounded-none text-foreground" onClick={onRetry}>
          Try again
        </Button>
      </div>
    );
  if (!empty) return null;
  return (
    <div className="flex flex-col items-start gap-2 px-2 text-xs text-muted-foreground">
      No mail account yet
      <Button size="sm" className="rounded-none" onClick={() => openSettings("account")}>
        Add account
      </Button>
    </div>
  );
}
