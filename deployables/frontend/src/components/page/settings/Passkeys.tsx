import { useState, type FormEvent } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { commands, type AimePasskey } from "@/bindings";
import AimeErrorText from "@/components/AimeErrorText";
import BrowserWait from "@/components/BrowserWait";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Skeleton } from "@/components/ui/skeleton";
import { aimeQueries } from "@/lib/aime";
import { unwrap } from "@/lib/drafts";
import { useAimeAction } from "@/lib/useAimeAction";
import PasswordField from "./PasswordField";
import QueryError from "./QueryError";

const formatTime = (time: string) => new Date(time).toLocaleString();

function useReload() {
  const queryClient = useQueryClient();
  return () =>
    queryClient.invalidateQueries({ queryKey: aimeQueries.passkeys.queryKey });
}

const NameField: React.FC<{
  label: string;
  value: string;
  onChange: (value: string) => void;
}> = ({ label, value, onChange }) => (
  <label className="flex flex-col gap-1 text-sm">
    {label}
    <Input
      required
      minLength={2}
      maxLength={64}
      // the server trims, a refused name after the browser would leave an unused passkey behind
      pattern={"\\s*\\S.*\\S\\s*"}
      title="At least 2 characters"
      value={value}
      onChange={(e) => onChange(e.target.value)}
    />
  </label>
);

const PasskeyEntry: React.FC<{ passkey: AimePasskey }> = ({ passkey }) => {
  const reload = useReload();
  const [mode, setMode] = useState<"show" | "rename" | "delete">("show");
  const [name, setName] = useState(passkey.name);
  const [password, setPassword] = useState("");

  const change = useAimeAction(async () => {
    if (mode === "rename")
      await unwrap(commands.aimeRenamePasskey(passkey.id, name.trim()));
    else await unwrap(commands.aimeDeletePasskey(passkey.id, password));
    await reload();
    setMode("show");
  });

  const open = (next: typeof mode) => {
    setMode(next);
    setName(passkey.name);
    setPassword("");
    change.reset();
  };

  const onSubmit = (event: FormEvent) => {
    event.preventDefault();
    if (!change.disabled) change.run();
  };

  return (
    <li className="flex flex-col gap-2 border-b py-3">
      <div className="flex items-center gap-3">
        <div className="flex flex-col mr-auto min-w-0">
          <span className="font-medium truncate">{passkey.name}</span>
          <span className="text-xs text-muted-foreground">
            Added {formatTime(passkey.created_at)}
            {passkey.last_used
              ? `, last used ${formatTime(passkey.last_used)}`
              : ", never used"}
          </span>
        </div>
        {mode === "show" && (
          <>
            <Button variant="outline" size="sm" onClick={() => open("rename")}>
              Rename
            </Button>
            <Button
              variant="destructive"
              size="sm"
              onClick={() => open("delete")}
            >
              Delete
            </Button>
          </>
        )}
      </div>
      {mode !== "show" && (
        <form className="flex flex-col gap-2 max-w-sm" onSubmit={onSubmit}>
          {mode === "rename" ? (
            <NameField label="New name" value={name} onChange={setName} />
          ) : (
            <PasswordField
              label="Password to delete the passkey"
              value={password}
              onChange={setPassword}
            />
          )}
          <AimeErrorText error={change.error} waitSecs={change.waitSecs} />
          <div className="flex gap-2">
            <Button
              type="submit"
              size="sm"
              variant={mode === "rename" ? "default" : "destructive"}
              disabled={change.disabled}
            >
              {mode === "rename" ? "Save" : "Delete passkey"}
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              onClick={() => open("show")}
            >
              Cancel
            </Button>
          </div>
        </form>
      )}
    </li>
  );
};

const AddPasskey: React.FC = () => {
  const reload = useReload();
  const [name, setName] = useState("");
  const [password, setPassword] = useState("");

  const add = useAimeAction(async () => {
    await unwrap(commands.aimeAddPasskey(name.trim(), password));
    setName("");
    setPassword("");
    await reload();
  });

  const onSubmit = (event: FormEvent) => {
    event.preventDefault();
    if (!add.disabled) add.run();
  };

  return (
    <form className="flex flex-col gap-3 max-w-sm" onSubmit={onSubmit}>
      <NameField
        label="Name of the new passkey, like phone"
        value={name}
        onChange={setName}
      />
      <PasswordField
        label="Password to add the passkey"
        value={password}
        onChange={setPassword}
      />
      <AimeErrorText error={add.error} waitSecs={add.waitSecs} />
      {add.isPending ? (
        <BrowserWait />
      ) : (
        <Button type="submit" className="self-start" disabled={add.disabled}>
          Add a passkey
        </Button>
      )}
    </form>
  );
};

const PasskeyList: React.FC = () => {
  const passkeys = useQuery(aimeQueries.passkeys);
  return (
    <>
      {passkeys.isPending && <Skeleton className="h-16 w-full" />}
      <QueryError query={passkeys} />
      <ul className="flex flex-col">
        {passkeys.data?.map((passkey) => (
          <PasskeyEntry passkey={passkey} key={passkey.id} />
        ))}
      </ul>
    </>
  );
};

/** Nothing at all while the server has passkeys turned off */
const Passkeys: React.FC = () => {
  const { data: offered } = useQuery(aimeQueries.passkeysOffered);
  if (!offered) return null;

  return (
    <div className="flex flex-col gap-3">
      <span className="text-xl font-heading">Passkeys</span>
      <p className="text-sm text-muted-foreground">
        A passkey logs you in with the fingerprint, face or PIN of your phone,
        computer or security key instead of your password. You use it in your
        browser, and it only works on the real page of the aime server, so a
        fake page cannot steal it. Your password keeps working.
      </p>
      <p className="text-sm text-muted-foreground">
        Good to know: the key of this device is made to withstand future quantum
        computers, passkeys are not yet.
      </p>
      <PasskeyList />
      <AddPasskey />
    </div>
  );
};

export default Passkeys;
