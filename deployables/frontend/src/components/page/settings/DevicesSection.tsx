import { useState, type FormEvent } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { commands, type AimeDevice } from "@/bindings";
import AimeErrorText from "@/components/AimeErrorText";
import ConfirmButton from "@/components/ConfirmButton";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Skeleton } from "@/components/ui/skeleton";
import { aimeQueries } from "@/lib/aime";
import { useAuthStore } from "@/lib/AuthStore";
import { unwrap } from "@/lib/drafts";
import { useAimeAction } from "@/lib/useAimeAction";
import AimeGate from "./AimeGate";
import QueryError from "./QueryError";

const formatTime = (time: string) => new Date(time).toLocaleString();

const DeviceEntry: React.FC<{ device: AimeDevice }> = ({ device }) => {
  const queryClient = useQueryClient();
  const reload = () =>
    queryClient.invalidateQueries({ queryKey: aimeQueries.devices.queryKey });

  /** null while not renaming */
  const [name, setName] = useState<string | null>(null);

  const rename = useAimeAction(async () => {
    await unwrap(commands.aimeRenameDevice(device.id, name!.trim()));
    await reload();
    setName(null);
  });
  const remove = useAimeAction(async () => {
    try {
      await unwrap(commands.aimeRemoveDevice(device.id));
    } finally {
      // also when it failed, it may be gone already
      await reload();
    }
  });

  const onRename = (event: FormEvent) => {
    event.preventDefault();
    if (!rename.disabled) rename.run();
  };

  return (
    <li className="flex flex-col gap-2 border-b py-3">
      <div className="flex items-center gap-3">
        {name === null ? (
          <>
            <div className="flex flex-col mr-auto min-w-0">
              <span className="font-medium truncate">
                {device.name}
                {device.current && (
                  <span className="text-muted-foreground font-normal">
                    {" "}
                    (this device)
                  </span>
                )}
              </span>
              <span className="text-xs text-muted-foreground">
                Added {formatTime(device.created_at)}
                {device.last_seen &&
                  `, last seen ${formatTime(device.last_seen)}`}
              </span>
            </div>
            <Button
              variant="outline"
              size="sm"
              onClick={() => setName(device.name)}
            >
              Rename
            </Button>
            {!device.current && (
              <ConfirmButton
                label={remove.isPending ? "Removing…" : "Remove"}
                question="It loses access at once."
                disabled={remove.disabled}
                onConfirm={remove.run}
              />
            )}
          </>
        ) : (
          <form className="flex flex-1 gap-2" onSubmit={onRename}>
            <Input
              autoFocus
              aria-label="Device name"
              required
              minLength={2}
              maxLength={64}
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
            <Button type="submit" disabled={rename.disabled}>
              {rename.isPending ? "Saving…" : "Save"}
            </Button>
            <Button
              type="button"
              variant="ghost"
              onClick={() => {
                setName(null);
                rename.reset();
              }}
            >
              Cancel
            </Button>
          </form>
        )}
      </div>
      <AimeErrorText
        error={rename.error ?? remove.error}
        waitSecs={rename.waitSecs || remove.waitSecs}
      />
    </li>
  );
};

const AddDevice: React.FC = () => {
  const [password, setPassword] = useState("");
  const create = useAimeAction(async () => {
    const token = await unwrap(commands.aimeCreateEnrollmentToken(password));
    setPassword("");
    return token;
  });

  const onSubmit = (event: FormEvent) => {
    event.preventDefault();
    if (!create.disabled) create.run();
  };

  return (
    <>
      <span className="text-xl font-heading">Add a device</span>
      <p className="text-sm text-muted-foreground">
        Create a token and enter it on the other device under Login with a
        token. It works once and gives full access to your account, so do not
        share it.
      </p>
      {create.data ? (
        <div className="flex flex-col gap-1">
          <code
            data-testid="enrollment-token"
            className="select-all rounded-md bg-muted p-2 font-mono"
          >
            {create.data.enrollment_token}
          </code>
          <span className="text-xs text-muted-foreground">
            Valid until {new Date(create.data.expires_at).toLocaleTimeString()}
          </span>
          <Button
            variant="outline"
            size="sm"
            className="self-start"
            onClick={create.reset}
          >
            Done
          </Button>
        </div>
      ) : (
        <form className="flex items-end gap-2" onSubmit={onSubmit}>
          <label className="flex flex-1 flex-col gap-1 text-sm">
            Your password
            <Input
              required
              type="password"
              autoComplete="current-password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
            />
          </label>
          <Button type="submit" disabled={create.disabled}>
            {create.isPending ? "Creating…" : "Create token"}
          </Button>
        </form>
      )}
      <AimeErrorText error={create.error} waitSecs={create.waitSecs} />
    </>
  );
};

const Devices: React.FC = () => {
  const devices = useQuery(aimeQueries.devices);
  const logOutEverywhere = useAimeAction(
    useAuthStore((state) => state.logOutEverywhere),
  );

  return (
    <>
      {devices.isPending && <Skeleton className="h-16 w-full" />}
      <QueryError query={devices} />
      <ul className="flex flex-col">
        {devices.data?.map((device) => (
          <DeviceEntry device={device} key={device.id} />
        ))}
      </ul>

      <AddDevice />

      <span className="text-xl font-heading">Log out everywhere</span>
      <p className="text-sm text-muted-foreground">
        Removes every device from your account, this one too. Each needs a new
        login afterwards.
      </p>
      <div>
        <ConfirmButton
          label={
            logOutEverywhere.isPending ? "Logging out…" : "Log out everywhere"
          }
          question="Remove all devices?"
          disabled={logOutEverywhere.disabled}
          onConfirm={logOutEverywhere.run}
        />
      </div>
      <AimeErrorText
        error={logOutEverywhere.error}
        waitSecs={logOutEverywhere.waitSecs}
      />
    </>
  );
};

const DevicesSection: React.FC = () => (
  <section className="flex flex-col gap-2 w-full">
    <span className="text-2xl font-heading">Devices</span>
    <AimeGate>
      <Devices />
    </AimeGate>
  </section>
);

export default DevicesSection;
