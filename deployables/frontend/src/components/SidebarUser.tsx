import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
} from "@/components/ui/sidebar";
import { useAuthStore } from "@/lib/AuthStore";
import { requestLogOut } from "@/lib/logOut";
import { LogOutIcon, Settings } from "lucide-react";
import { useNavigationStore } from "@/lib/NavigationStore";

export function SidebarUser() {
  const status = useAuthStore((state) => state.status);
  const email = useAuthStore((state) => state.email);

  const loggedIn = status === "loggedIn";
  const initials = loggedIn ? (email ?? "ai").substring(0, 2) : "!";
  const title = {
    loading: "",
    loggedOut: "Not logged in",
    unavailable: "Login not available",
    loggedIn: email ?? "aime account",
  }[status];

  const openSettings = useNavigationStore((state) => state.openSettings);

  return (
    <SidebarMenu>
      <SidebarMenuItem>
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <SidebarMenuButton
              size="lg"
              className="data-[state=open]:bg-sidebar-accent data-[state=open]:text-sidebar-accent-foreground
              w-full m-0 hover:bg-border transition"
            >
              <div className="h-8 w-8 rounded-full text-center flex bg-muted items-center justify-center outline-border outline text-foreground">
                {initials}
              </div>
              <div className="grid flex-1 text-left text-sm leading-tight">
                <span className="truncate font-medium text-foreground">
                  {title}
                </span>
                {status === "loggedOut" && (
                  <span className="truncate text-xs text-muted-foreground">
                    Log in to use aime
                  </span>
                )}
              </div>
            </SidebarMenuButton>
          </DropdownMenuTrigger>
          {/* Dropdown Menu when you click on the user */}
          <DropdownMenuContent
            className="w-fit"
            side="right"
            align="end"
            sideOffset={4}
          >
            {/* a menu item, so the arrow keys reach it */}
            <DropdownMenuItem
              className="gap-2 py-2"
              onClick={() => openSettings("account")}
            >
              <div
                aria-hidden
                className="h-8 w-8 rounded-full text-center flex bg-muted
                items-center justify-center outline outline-border"
              >
                {initials}
              </div>
              <span className="truncate font-medium">
                {status === "loggedOut" ? "Log in or sign up" : title}
              </span>
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            <DropdownMenuItem
              onClick={() =>
                openSettings("application")
              }
            >
              <Settings />
              Settings
            </DropdownMenuItem>
            {loggedIn && (
              <>
                <DropdownMenuSeparator />
                <DropdownMenuItem
                  onClick={() => {
                    // the store keeps the reason as a notice
                    requestLogOut("device").catch(() => {});
                  }}
                >
                  <LogOutIcon />
                  Log out
                </DropdownMenuItem>
              </>
            )}
          </DropdownMenuContent>
        </DropdownMenu>
      </SidebarMenuItem>
    </SidebarMenu>
  );
}
