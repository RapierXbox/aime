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

const TITLES: Record<LogOutQuestion["scope"], string> = {
  device: "Log out?",
  everywhere: "Log out everywhere?",
  deleted: "Your account was deleted",
  removed: "This device was removed from your account",
};

type Left = Pick<LogOutQuestion, "hasKey" | "copies" | "oldKey">;

function left({ hasKey, copies, oldKey }: Left) {
  const mail =
    copies === 1 ? "a copy of your mail" : `${copies} copies of your mail`;
  return [
    hasKey && "the key for your backups",
    oldKey && "a backup key from before that no account uses",
    copies > 0 && `${mail} from a restore, not encrypted`,
  ]
    .filter(Boolean)
    .join(", and ");
}

function Question({ question }: { question: LogOutQuestion }) {
  const queryClient = useQueryClient();
  const [remove, setRemove] = useState(false);
  const { scope } = question;
  const after = scope === "deleted" || scope === "removed";
  // the logout can work and the removal not, the second try must not log out again
  const [loggedOut, setLoggedOut] = useState(after);

  // live, a backup that was running may be done while the dialog is open
  const status = useBackupStatus().data;
  const busy = status?.activity.kind === "Running";
  const stillHere =
    status &&
    left({
      hasKey: status.enabled,
      copies: status.copies.length,
      oldKey: false,
    });
  // without the status nothing can be removed, an unclaimed key never is from here
  const removable = question.hasKey || question.copies > 0;

  const confirm = useAimeAction(async () => {
    let failed: { error: unknown } | null = null;
    if (!loggedOut && scope !== "deleted" && scope !== "removed") {
      try {
        await logOut(scope);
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
      <DialogTitle>{TITLES[scope]}</DialogTitle>
      <DialogDescription>
        {question.unknown
          ? "Could not check what this computer keeps. A backup key and copies of your mail, not encrypted, may be left on it."
          : `This computer keeps ${left(question)}. Your mail stays here too.`}
      </DialogDescription>
      {removable && (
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
      )}
      {busy && removable && (
        <p className="text-muted-foreground">
          A backup or restore is running, they can be removed when it is done.
        </p>
      )}
      {remove && (
        <p role="alert" className="text-destructive">
          {scope === "deleted"
            ? "The key and the copies are deleted for good. The backups on the server were deleted with the account."
            : "Without the 12 words of the key your backups on the server are lost, nobody can open them. Copies from a restore are deleted for good."}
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
          {after ? "Keep" : loggedOut ? "Close" : "Cancel"}
        </Button>
        {(removable || !after) && (
          <Button
            variant={remove ? "destructive" : "default"}
            disabled={confirm.disabled || (after && !remove)}
            onClick={confirm.run}
          >
            {loggedOut && confirm.error !== null
              ? "Try again"
              : after
                ? "Remove"
                : remove
                  ? "Log out and remove"
                  : "Log out"}
          </Button>
        )}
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
