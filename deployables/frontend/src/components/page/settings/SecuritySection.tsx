import { useState, type FormEvent } from "react";
import { commands } from "@/bindings";
import AimeErrorText from "@/components/AimeErrorText";
import { Button } from "@/components/ui/button";
import { isPasswordLongEnough, MIN_PASSWORD_LENGTH } from "@/lib/aime";
import { useAuthStore } from "@/lib/AuthStore";
import { askAfterLogOut } from "@/lib/logOut";
import { unwrap } from "@/lib/drafts";
import { useAimeAction } from "@/lib/useAimeAction";
import AimeGate from "./AimeGate";
import Passkeys from "./Passkeys";
import PasswordField from "./PasswordField";

const ChangePassword: React.FC = () => {
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [repeated, setRepeated] = useState("");
  const [problem, setProblem] = useState<string | null>(null);

  const change = useAimeAction(async () => {
    await unwrap(commands.aimeChangePassword(current, next));
    setCurrent("");
    setNext("");
    setRepeated("");
  });

  const onSubmit = (event: FormEvent) => {
    event.preventDefault();
    if (change.disabled) return;
    if (!isPasswordLongEnough(next))
      return setProblem(
        `The new password needs at least ${MIN_PASSWORD_LENGTH} characters.`,
      );
    if (next !== repeated)
      return setProblem("The new passwords are not the same.");
    setProblem(null);
    change.run();
  };

  return (
    <form className="flex flex-col gap-3 max-w-sm" onSubmit={onSubmit}>
      <span className="text-xl font-heading">Change password</span>
      <PasswordField
        label="Current password"
        value={current}
        onChange={setCurrent}
      />
      <PasswordField
        label="New password"
        isNew
        value={next}
        onChange={setNext}
      />
      <PasswordField
        label="Repeat new password"
        isNew
        value={repeated}
        onChange={setRepeated}
      />
      <p className="text-xs text-muted-foreground">
        Other devices stay logged in with their own key and passkeys keep
        working. Remove the ones you do not trust anymore.
      </p>
      {problem ? (
        <p role="alert" className="text-sm text-destructive">
          {problem}
        </p>
      ) : (
        <AimeErrorText error={change.error} waitSecs={change.waitSecs} />
      )}
      {change.isSuccess && (
        <p role="status" className="text-sm">
          Password changed.
        </p>
      )}
      <Button type="submit" className="self-start" disabled={change.disabled}>
        {change.isPending ? "Changing…" : "Change password"}
      </Button>
    </form>
  );
};

const DeleteAccount: React.FC = () => {
  const [password, setPassword] = useState("");
  const deleteAccount = useAuthStore((state) => state.deleteAccount);
  const remove = useAimeAction(async () => {
    await deleteAccount(password);
    await askAfterLogOut("deleted");
  });

  const onSubmit = (event: FormEvent) => {
    event.preventDefault();
    if (!remove.disabled) remove.run();
  };

  return (
    <form className="flex flex-col gap-3 max-w-sm" onSubmit={onSubmit}>
      <span className="text-xl font-heading">Delete account</span>
      <p className="text-sm text-muted-foreground">
        Deletes your account with its credits, devices and backups on the
        server. This cannot be undone. Mail on this device stays.
      </p>
      <PasswordField
        label="Password to delete the account"
        value={password}
        onChange={setPassword}
      />
      <AimeErrorText error={remove.error} waitSecs={remove.waitSecs} />
      <Button
        type="submit"
        variant="destructive"
        className="self-start"
        disabled={remove.disabled}
      >
        {remove.isPending ? "Deleting…" : "Delete account"}
      </Button>
    </form>
  );
};

const SecuritySection: React.FC = () => (
  <section className="flex w-full flex-col gap-3">
    <h1 className="mb-3 font-heading text-2xl font-medium">Security</h1>
    <AimeGate>
      <div className="flex flex-col gap-8">
        <ChangePassword />
        <Passkeys />
        <DeleteAccount />
      </div>
    </AimeGate>
  </section>
);

export default SecuritySection;
