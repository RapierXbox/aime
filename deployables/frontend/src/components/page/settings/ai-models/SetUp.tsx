import type { Provider, ProviderKind } from "@/bindings";
import { Button } from "@/components/ui/button";
import { useAuthStore } from "@/lib/AuthStore";
import { useNavigationStore } from "@/lib/NavigationStore";
import ChatGptLogIn from "./ChatGptLogIn";
import ProviderForm from "./ProviderForm";

/** What it takes to use a kind of provider, or to change one that is there */
export default function SetUp({
  kind,
  ...props
}: {
  kind: ProviderKind;
  provider?: Provider;
  onSaved: (provider: Provider) => void;
  onCancel: () => void;
  onBusyChange: (busy: boolean) => void;
}) {
  const loggedIn = useAuthStore((it) => it.status === "loggedIn");
  const openSettings = useNavigationStore((it) => it.openSettings);

  if (kind === "ChatGpt") return <ChatGptLogIn {...props} />;
  if (kind === "Aime" && !loggedIn)
    return (
      <div className="flex flex-col items-start gap-3 text-sm">
        <p className="text-muted-foreground">
          This uses the credits of your aime account, and you are logged out.
        </p>
        <Button size="sm" onClick={() => openSettings("account")}>
          Log in
        </Button>
      </div>
    );
  return <ProviderForm kind={kind} {...props} />;
}
