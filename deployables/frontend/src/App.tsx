/* eslint-disable @typescript-eslint/no-unused-vars */
import { Activity, Suspense, lazy, useEffect, useState } from "react";
import "./App.css";

import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  SidebarInset,
  SidebarProvider,
  SidebarTrigger,
} from "@/components/ui/sidebar";
import { AppSidebar } from "./components/ui/AppSidebar";
import { useNavigationStore } from "./lib/NavigationStore";
import Settings from "./components/page/Settings";
import {
  Dialog,
  DialogContent,
  DialogTitle,
} from "./components/ui/dialog";
import DraftSync from "./components/page/drafts/DraftSync";
import AimeSession from "./components/AimeSession";
import { invalidationKeys } from "./lib/invalidation";
import { flushAllDrafts } from "./lib/DraftStore";
import ListPane from "./components/page/ListPane";
import ChatPane from "./components/page/chat/ChatPane";
import { Button } from "./components/ui/button";
import { layoutOf, MIDDLE_MIN, Pane } from "./components/ui/pane";
import { MessageView } from "./components/page/inbox/MessageView";
import EmptyPanel from "./components/EmptyPanel";
import { followTheme } from "./lib/theme";

import { QueryClient, QueryClientProvider, useQuery } from "@tanstack/react-query";
import { List, Maximize2, MessageSquare, PanelLeftOpen, RefreshCw } from "lucide-react";
import { commands, events, type MailBox } from "@/bindings";
import { qk } from "@/lib/queryKeys";
import { accountSyncState, subscribeSyncJobs, useSyncStore } from "@/lib/SyncStore";
import { subscribeChats, useChatStore } from "@/lib/chats";
import { cn } from "@/lib/utils";

const DraftComposer = lazy(() => import("./components/page/drafts/DraftComposer"));

function App() {
  // because the server actively invalidates the cache, we can set an infinite
  // stale time to avoid unnecessary refetches, might lead to cache stale issues though
  const [queryClient, _] = useState(
    () =>
      new QueryClient({
        defaultOptions: {
          queries: {
            staleTime: Infinity,
          },
        },
      }),
  );

  // tanstack query client invalidation is handled
  // via events emitted from the rust backend in the repo layer
  useEffect(() => {
    const unlisten = events.invalidateEvent.listen(ev => {
      for (const queryKey of invalidationKeys(ev.payload)) void queryClient.invalidateQueries({ queryKey });
    });

    return () => {
      unlisten.then(f => f());
    };
  }, [queryClient]);

  useEffect(() => {
    const listening = subscribeSyncJobs();
    return () => void listening.then((unlisten) => unlisten());
  }, []);

  useEffect(() => subscribeChats(), []);

  useEffect(() => {
    const appWindow = getCurrentWindow();
    let closing = false;
    const listener = appWindow.onCloseRequested(async (event) => {
      if (closing) return;
      event.preventDefault();
      try { await flushAllDrafts(); closing = true; await appWindow.close(); }
      catch { closing = false; }
    });
    return () => { void listener.then((unlisten) => unlisten()); };
  }, []);

  useEffect(() => followTheme(), []);

  // the inbox stays selected during a search, but is not shown
  const inbox = useNavigationStore((it) => it.search === null ? it.inbox : null);
  const settings = useNavigationStore((it) => it.settings);
  const closeSettings = useNavigationStore((it) => it.closeSettings);
  const rightPanel = useNavigationStore((it) => it.rightPanel);
  const chat = useNavigationStore((it) => it.chat);
  const chatFull = useNavigationStore((it) => it.chatFull);

  // a closed chat is only hidden, so what was typed is there when it is shown again
  const [lastChat, setLastChat] = useState(chat);
  if (chat && chat !== lastChat) setLastChat(chat);

  const [listOpen, setListOpen] = useState(true);
  // whoever picks a mailbox wants to see it
  useEffect(
    () =>
      useNavigationStore.subscribe((now, before) => {
        if (now.inbox !== before.inbox || now.search !== before.search || now.list !== before.list) setListOpen(true);
      }),
    [],
  );

  const layout = layoutOf({ listOpen, panelOpen: rightPanel !== null, chatOpen: chat !== null, chatFull });

  return (
    <QueryClientProvider client={queryClient}>
      <DraftSync />
      <AimeSession />
      <SidebarProvider className="h-svh">
        <AppSidebar side="left" className="" />
        <SidebarInset className="min-h-0 overflow-hidden">
          <header
            className="flex h-8 shrink-0 items-center gap-2 transition-[width,height]
            ease-linear group-has-data-[collapsible=icon]/sidebar-wrapper:h-12
            outline outline-border bg-muted
            "
          >
            <SidebarTrigger
              className="hover:bg-border ml-1"
              color="var(--muted-foreground)"
            />
            <Button
              variant="ghost"
              size="icon-sm"
              className="-ml-2 rounded-none text-muted-foreground hover:bg-border"
              aria-label={listOpen ? "Hide list" : "Show list"}
              title={listOpen ? "Hide list" : "Show list"}
              onClick={() => setListOpen(!listOpen)}
            >
              <List />
            </Button>
            <div className="ml-auto flex min-w-0 items-center">
              {inbox && (
                <InboxHeaderTools
                  accountId={inbox.accountId}
                  inboxId={inbox.inboxId}
                />
              )}
              <ChatHeaderTools lastChat={lastChat} />
            </div>
          </header>
          <div className="@container flex flex-1 min-h-0 overflow-x-auto overflow-y-hidden">
            {/* persists component state while improving performance, hides the component while settings are open */}
            <Activity mode={settings ? "hidden" : "visible"}>
              {/* panes are hidden and not removed, so they keep their state and scroll position */}
              <Activity mode={layout.list ? "visible" : "hidden"}>
                <Pane name="list" label="Resize list" className={cn("border-r border-border", PANE_IN, { "@max-[912px]:hidden": layout.chat === "beside" })}>
                  <ListPane />
                </Pane>
              </Activity>
              <Activity mode={layout.middle ? "visible" : "hidden"}>
                <div className={cn("flex-1 overflow-y-auto", PANE_IN, { "@max-[712px]:min-w-[230px]!": layout.chat === "beside" })} style={{ minWidth: MIDDLE_MIN }}>
                  {rightPanel ? (
                    rightPanel.view === "draft" ? <Suspense fallback={<p className="p-4 text-sm">Loading composer…</p>}><DraftComposer key={rightPanel.draftId} accountId={rightPanel.accountId} draftId={rightPanel.draftId} /></Suspense> : <MessageView
                      accountId={rightPanel.accountId}
                      message={rightPanel.message}
                    />
                  ) : (
                    <EmptyPanel />
                  )}
                </div>
              </Activity>
              {lastChat && (
                <Activity mode={layout.chat === "hidden" ? "hidden" : "visible"}>
                  <Pane
                    name="chat"
                    label="Resize chat"
                    grow={layout.chat === "full"}
                    className={cn(PANE_IN, { "border-l border-border": layout.chat === "beside" })}
                  >
                    <ChatPane id={lastChat.id} beside={layout.chat === "beside"} />
                  </Pane>
                </Activity>
              )}
            </Activity>
          </div>
        </SidebarInset>
      </SidebarProvider>
      <Dialog open={!!settings} onOpenChange={(open) => !open && closeSettings()}>
        <DialogContent aria-describedby={undefined} className="flex h-[min(88vh,52rem)] gap-0 rounded-none p-0 sm:max-w-[min(56rem,calc(100%-2rem))]">
          <DialogTitle className="sr-only">Settings</DialogTitle>
          {/* Settings throws without a section; content stays mounted during the close animation */}
          {settings && <Settings />}
        </DialogContent>
      </Dialog>
    </QueryClientProvider>
  );
}

// next to a chat the list needs 200 + 340 + 372, the smallest widths of the panes in ui/pane.tsx. Below that
// it is hidden, and below 340 + 372 the mail gets narrower, down to what the smallest window leaves.
// only the pane that appears fades in. a moving width would wrap the text of the others again and again
const PANE_IN = "animate-in fade-in duration-200 motion-reduce:animate-none";

// shows and hides the chat, and the mail or draft beside it
function ChatHeaderTools({ lastChat }: { lastChat: { id: string | null } | null }) {
  const { chat, chatFull, rightPanel, newChat, closeChat, setChatFull } = useNavigationStore();

  const showChat = () => {
    const exists = useChatStore.getState().chats?.some((it) => it.id === lastChat?.id);
    if (exists) useNavigationStore.setState({ chat: lastChat, chatFull: false });
    else newChat();
  };
  const panelName = rightPanel?.view === "draft" ? "draft" : "mail";

  return (
    <div className="flex shrink-0 items-center gap-1 pr-1">
      <Button
        variant="ghost"
        size="xs"
        className="rounded-none text-muted-foreground hover:bg-border"
        onClick={chat ? closeChat : showChat}
      >
        <MessageSquare />
        {chat ? "Hide chat" : "Show chat"}
      </Button>
      {chat && rightPanel && (
        <Button
          variant="outline"
          size="xs"
          className="rounded-none border-muted-foreground/60"
          onClick={() => setChatFull(!chatFull)}
        >
          {chatFull ? <PanelLeftOpen /> : <Maximize2 />}
          {chatFull ? `Show ${panelName}` : `Hide ${panelName}`}
        </Button>
      )}
    </div>
  );
}

// account name + inbox label + sync button, top right of the app header.
// Reuses the qk.accounts query the sidebar already populated, so this is cache-only.
function InboxHeaderTools({
  accountId,
  inboxId,
}: {
  accountId: string;
  inboxId: MailBox;
}) {
  const accounts = useQuery({
    queryKey: qk.accounts,
    queryFn: () =>
      commands.emailListAccounts().then((it) => {
        if (it.status === "error") throw it.error;
        return it.data;
      }),
  });
  const account = accounts.data?.find((it) => it.id === accountId);
  const accountName = account?.name;

  const { status } = useSyncStore((s) => accountSyncState(s, accountId));
  const sync = useSyncStore((s) => s.sync);

  return (
    <div className="flex min-w-0 items-center gap-2 mx-2 select-none">
      <span className="min-w-0 truncate font-heading text-muted-foreground">
        {accountName ? `${accountName} — ${inboxId}` : inboxId}
      </span>
      <button
        type="button"
        title={`Sync ${accountName ?? ""}`}
        disabled={status === "syncing" || account?.signed_out}
        onClick={() => sync(accountId)}
        className="hover:bg-border p-1 cursor-pointer disabled:cursor-default"
      >
        <RefreshCw
          className={cn("size-4 text-muted-foreground", {
            "animate-spin": status === "syncing",
            "text-destructive": status === "error",
          })}
        />
      </button>
    </div>
  );
}

export default App;
