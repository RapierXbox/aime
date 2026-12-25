import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { commands } from "@/bindings";
import AimeErrorText from "@/components/AimeErrorText";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import { useAuthStore } from "@/lib/AuthStore";
import { useBackupStatus } from "@/lib/backup";
import { unwrap } from "@/lib/drafts";
import { logOut, useLogOutStore, type LogOutQuestion } from "@/lib/logOut";
import { qk } from "@/lib/queryKeys";
import { useAimeAction } from "@/lib/useAimeAction";

const close = () => useLogOutStore.setState({ question: null });

function left({ hasKey, copies }: Pick<LogOutQuestion, "hasKey" | "copies">) {
  const mail =
    copies === 1 ? "a copy of your mail" : `${copies} copies of your mail`;
  return [
    hasKey && "the key for your backups",
    copies > 0 && `${mail} from a restore, not encrypted`,
  ]
    .filter(Boolean)
    .join(", and ");
}

function Question({ question }: { question: LogOutQuestion }) {
  const queryClient = useQueryClient();
  const [remove, setRemove] = useState(false);
  // the logout can work and the removal not, the second try must not log out again
  const [loggedOut, setLoggedOut] = useState(false);

  // live, a backup that was running may be done while the dialog is open
  const status = useBackupStatus().data;
  const busy = status?.activity.kind === "Running";
  const stillHere =
    status && left({ hasKey: status.enabled, copies: status.copies.length });

  const confirm = useAimeAction(async () => {
    let failed: { error: unknown } | null = null;
    if (!loggedOut) {
      try {
        await logOut(question.scope);
      } catch (error) {
        // the login can be gone even so, then the removal still has to happen
        await useAuthStore.getState().restore();
        if (useAuthStore.getState().status !== "loggedOut") throw error;
        failed = { error };
      }
      setLoggedOut(true);
    }
    if (remove) {
      try {
        await unwrap(commands.backupRemoveLocal());
      } finally {
        // also when it failed, a part may be gone
        await queryClient.invalidateQueries({ queryKey: qk.backup });
      }
    }
    if (failed) throw failed.error;
    close();
  });

  // closing while it runs would hide what did not work
  const stay = (event: Event) => {
    if (confirm.isPending) event.preventDefault();
  };

  return (
    <DialogContent
      showCloseButton={false}
      onEscapeKeyDown={stay}
      onInteractOutside={stay}
    >
      <DialogTitle>
        {question.scope === "everywhere" ? "Log out everywhere?" : "Log out?"}
      </DialogTitle>
      <DialogDescription>
        This computer keeps {left(question)}. Your mail stays here too.
      </DialogDescription>
      <label className="flex items-start gap-2">
        <input
          type="checkbox"
          className="mt-1"
          checked={remove}
          disabled={busy || confirm.isPending}
          onChange={(e) => setRemove(e.target.checked)}
        />
        <span>Also remove them from this computer</span>
      </label>
      {busy && (
        <p className="text-muted-foreground">
          A backup or restore is running, they can be removed when it is done.
        </p>
      )}
      {remove && (
        <p role="alert" className="text-destructive">
          Without the 12 words of the key your backups on the server are lost,
          nobody can open them. Copies from a restore are deleted for good.
        </p>
      )}
      <AimeErrorText error={confirm.error} waitSecs={confirm.waitSecs} />
      {loggedOut && confirm.error !== null && (
        <p>
          You are logged out, but not everything was removed.
          {stillHere && ` This computer still keeps ${stillHere}.`}
        </p>
      )}
      <div className="flex justify-end gap-2">
        <Button variant="ghost" disabled={confirm.isPending} onClick={close}>
          {loggedOut ? "Close" : "Cancel"}
        </Button>
        <Button
          variant={remove ? "destructive" : "default"}
          disabled={confirm.disabled}
          onClick={confirm.run}
        >
          {loggedOut ? "Try again" : remove ? "Log out and remove" : "Log out"}
        </Button>
      </div>
    </DialogContent>
  );
}

/** Asks what should happen with what a logout leaves on this computer */
export default function LogOutDialog() {
  const question = useLogOutStore((state) => state.question);

  return (
    <Dialog open={question !== null} onOpenChange={(open) => !open && close()}>
      {question && <Question question={question} />}
    </Dialog>
  );
}
