import { useState, type FormEvent } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Progress as ProgressBar } from "radix-ui";
import {
  commands,
  type Backup,
  type BackupActivity,
  type BackupList as List,
  type BackupProblem,
  type BackupStep,
  type LocalCopy,
  type NewBackupKey,
} from "@/bindings";
import AimeErrorText from "@/components/AimeErrorText";
import ConfirmButton from "@/components/ConfirmButton";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Skeleton } from "@/components/ui/skeleton";
import { aimeQueries, retryAfterSecs } from "@/lib/aime";
import { formatSize, formatUnixTime, useBackupStatus } from "@/lib/backup";
import { flushAllDrafts } from "@/lib/DraftStore";
import { unwrap } from "@/lib/drafts";
import { qk } from "@/lib/queryKeys";
import { useAimeAction } from "@/lib/useAimeAction";
import AimeGate from "./AimeGate";
import QueryError from "./QueryError";

/** Loads again what depends on the key */
function useKeyChanged() {
  const queryClient = useQueryClient();
  return () =>
    Promise.all([
      queryClient.invalidateQueries({ queryKey: qk.backup }),
      queryClient.invalidateQueries({ queryKey: qk.aimeBackups }),
    ]);
}

const NewKey: React.FC<{ backupKey: NewBackupKey; onCancel: () => void }> = ({
  backupKey: { words, qr_code },
  onCancel,
}) => {
  const [written, setWritten] = useState(false);
  const keyChanged = useKeyChanged();
  const keep = useAimeAction(async () => {
    await unwrap(commands.backupKeepNewKey());
    await keyChanged();
  });

  return (
    <div className="flex flex-col gap-3">
      <span className="text-xl font-heading">Your key</span>
      <p className="text-sm">
        Write down these 12 words in this order. They are shown only now.{" "}
        <strong>
          Without them your backups are lost, nobody can recover them.
        </strong>{" "}
        Everyone who has them can read your backups.
      </p>
      <div className="flex flex-wrap items-center gap-4">
        <ol className="grid grid-cols-3 gap-x-6 gap-y-1 rounded-md bg-muted p-3 font-mono text-sm">
          {words.map((word, i) => (
            <li key={i} className="select-text">
              <span className="text-muted-foreground">{i + 1}.</span> {word}
            </li>
          ))}
        </ol>
        <figure className="flex w-36 flex-col gap-1">
          <img
            alt="QR code with the 12 words"
            className="rounded-md bg-white"
            src={`data:image/svg+xml,${encodeURIComponent(qr_code)}`}
          />
          <figcaption className="text-xs text-muted-foreground">
            The same words, to scan with another device
          </figcaption>
        </figure>
      </div>
      <label className="flex items-center gap-2 text-sm">
        <input
          type="checkbox"
          checked={written}
          onChange={(e) => setWritten(e.target.checked)}
        />
        I have written down the words
      </label>
      <AimeErrorText error={keep.error} />
      <div className="flex gap-2">
        <Button disabled={!written || keep.disabled} onClick={keep.run}>
          Turn on
        </Button>
        <Button variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
      </div>
    </div>
  );
};

const EnterKey: React.FC<{ onCancel: () => void }> = ({ onCancel }) => {
  const [words, setWords] = useState("");
  const keyChanged = useKeyChanged();
  const enter = useAimeAction(async () => {
    await unwrap(commands.backupEnterKey(words));
    await keyChanged();
  });

  const onSubmit = (event: FormEvent) => {
    event.preventDefault();
    if (!enter.disabled) enter.run();
  };

  return (
    <form className="flex flex-col gap-2" onSubmit={onSubmit}>
      <label className="flex flex-col gap-1 text-sm">
        The 12 words of your key
        <Input
          autoFocus
          required
          autoComplete="off"
          spellCheck={false}
          className="font-mono"
          value={words}
          onChange={(e) => setWords(e.target.value)}
        />
      </label>
      <AimeErrorText error={enter.error} waitSecs={enter.waitSecs} />
      <div className="flex gap-2">
        <Button type="submit" disabled={enter.disabled}>
          {enter.isPending ? "Checking…" : "Turn on"}
        </Button>
        <Button type="button" variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
      </div>
    </form>
  );
};

const TurnOn: React.FC = () => {
  const [entering, setEntering] = useState(false);
  const newKey = useAimeAction(() => unwrap(commands.backupNewKey()));

  if (newKey.data)
    return <NewKey backupKey={newKey.data} onCancel={newKey.reset} />;
  if (entering) return <EnterKey onCancel={() => setEntering(false)} />;
  return (
    <>
      <span className="text-xs text-muted-foreground">
        The backup is off and nothing is sent.
      </span>
      <div className="flex gap-2">
        <Button disabled={newKey.disabled} onClick={newKey.run}>
          Turn on with a new key
        </Button>
        <Button variant="outline" onClick={() => setEntering(true)}>
          I have a key
        </Button>
      </div>
      <AimeErrorText error={newKey.error} />
    </>
  );
};

/** A key that an older version of the app stored for whoever was logged in */
const OldKey: React.FC<{ busy: boolean }> = ({ busy }) => {
  const keyChanged = useKeyChanged();
  const claim = useAimeAction(async () => {
    await unwrap(commands.backupClaimKey());
    await keyChanged();
  });
  const forget = useAimeAction(async () => {
    await unwrap(commands.backupForgetOldKey());
    await keyChanged();
  });

  return (
    <>
      <p className="text-sm">
        This computer has a backup key from before that is not tied to an
        account. Use it here if it is yours.
      </p>
      <div className="flex gap-2">
        <Button disabled={busy || claim.disabled} onClick={claim.run}>
          Use it for this account
        </Button>
        <ConfirmButton
          label="Forget it"
          question="Without its 12 words the backups that were made with it are lost. This cannot be undone."
          disabled={busy || forget.disabled}
          onConfirm={forget.run}
        />
      </div>
      <AimeErrorText
        error={claim.error ?? forget.error}
        waitSecs={claim.waitSecs}
      />
    </>
  );
};

const STEPS: Record<BackupStep, string> = {
  Copying: "Copying your mail",
  Encrypting: "Encrypting",
  Uploading: "Uploading",
  Downloading: "Downloading",
  Decrypting: "Decrypting",
  Checking: "Checking",
};

const Activity: React.FC<{ activity: BackupActivity }> = ({ activity }) => {
  switch (activity.kind) {
    case "Idle":
      return null;
    case "Failed":
      return (
        <div>
          <AimeErrorText
            error={activity.error}
            waitSecs={retryAfterSecs(activity.error) ?? 0}
          />
          <p className="text-xs text-muted-foreground">
            Your mail and your other backups are as they were.
          </p>
        </div>
      );
    case "Running":
      return (
        <div className="flex flex-col gap-1.5">
          <span className="text-xs text-muted-foreground">
            {STEPS[activity.step]}…
          </span>
          <ProgressBar.Root
            value={activity.percent}
            aria-label={STEPS[activity.step]}
            className="w-full h-1.5 bg-muted overflow-hidden rounded-full"
          >
            <ProgressBar.Indicator
              className="h-full bg-primary transition-transform rounded-full"
              style={{
                transform: `translateX(-${100 - activity.percent}%)`,
              }}
            />
          </ProgressBar.Root>
        </div>
      );
  }
};

const PROBLEMS: Record<BackupProblem, string> = {
  NoKey: "enter its key to restore it",
  OtherKey: "made with another key",
  TooNew: "needs a newer version of the app",
};

const BackupEntry: React.FC<{
  backup: Backup;
  /** without it there is nothing to restore */
  only: boolean;
  /** the account has no other backup */
  last: boolean;
  busy: boolean;
}> = ({ backup, only, last, busy }) => {
  const queryClient = useQueryClient();
  const remove = useAimeAction(async () => {
    await unwrap(commands.backupDelete(backup.id));
    await queryClient.invalidateQueries({ queryKey: qk.aimeBackups });
  });

  return (
    <li className="flex flex-col gap-2 border-b py-3">
      <div className="flex items-center gap-3">
        <div className="flex flex-col mr-auto min-w-0">
          <span className="font-medium">
            {formatUnixTime(backup.created_at)}
          </span>
          <span className="text-xs text-muted-foreground">
            {formatSize(backup.size_bytes)}
            {backup.problem && `, ${PROBLEMS[backup.problem]}`}
          </span>
        </div>
        {!backup.problem && (
          <Button
            variant="outline"
            size="sm"
            disabled={busy}
            // the result comes with the status
            onClick={() => void commands.backupRestore(backup.id)}
          >
            Download
          </Button>
        )}
        <ConfirmButton
          label={remove.isPending ? "Deleting…" : "Delete"}
          question={
            only
              ? "This is the only backup you can restore. Until you make a new one there is none. This cannot be undone."
              : last
                ? "This is the only backup of your account. This cannot be undone."
                : "This cannot be undone."
          }
          disabled={busy || remove.disabled}
          onConfirm={remove.run}
        />
      </div>
      <AimeErrorText error={remove.error} waitSecs={remove.waitSecs} />
    </li>
  );
};

const usedSpace = ({ storage_used_bytes, storage_limit_bytes }: List) =>
  storage_limit_bytes === null
    ? `${formatSize(storage_used_bytes)} in total.`
    : `${formatSize(storage_used_bytes)} of ${formatSize(storage_limit_bytes)} used.`;

const BackupList: React.FC<{ busy: boolean }> = ({ busy }) => {
  const list = useQuery(aimeQueries.backups);
  const usable = list.data?.backups.filter((it) => !it.problem) ?? [];

  return (
    <>
      <span className="text-xl font-heading">On the aime server</span>
      {list.isPending && <Skeleton className="h-16 w-full" />}
      <QueryError query={list} />
      {list.data && (
        <>
          <p className="text-sm text-muted-foreground">
            {list.data.backups.length === 0
              ? "There are no backups yet."
              : `${usedSpace(list.data)} To restore a backup, download it first. Your mail stays as it is until you confirm.`}
          </p>
          <ul className="flex flex-col">
            {list.data.backups.map((backup) => (
              <BackupEntry
                backup={backup}
                only={usable.length === 1 && usable[0] === backup}
                last={list.data.backups.length === 1}
                busy={busy}
                key={backup.id}
              />
            ))}
          </ul>
        </>
      )}
    </>
  );
};

const MailBackup: React.FC = () => {
  const status = useBackupStatus();
  const keyChanged = useKeyChanged();
  const turnOff = useAimeAction(async () => {
    await unwrap(commands.backupForgetKey());
    await keyChanged();
  });

  if (!status.data)
    return status.error ? (
      <QueryError query={status} />
    ) : (
      <Skeleton className="h-16 w-full" />
    );
  const { enabled, unclaimed, activity } = status.data;
  const busy = activity.kind === "Running";

  return (
    <>
      <p className="text-sm text-muted-foreground">
        Keeps copies of your mail, drafts and search index on the aime server.
        They are encrypted on this device with a key that only you have, so
        nobody else can read them. If you lose the key, the backups are lost
        too. Logins are not part of a backup.
      </p>
      {enabled ? (
        <>
          <div className="flex items-center gap-2">
            <Button
              disabled={busy}
              // the result comes with the status
              onClick={() => void commands.backupCreate()}
            >
              Back up now
            </Button>
            <ConfirmButton
              label="Turn off"
              question="This device forgets the key, the backups stay. You need the 12 words to use them again."
              disabled={busy || turnOff.disabled}
              onConfirm={turnOff.run}
            />
          </div>
          <AimeErrorText error={turnOff.error} />
        </>
      ) : (
        <>
          {unclaimed && <OldKey busy={busy} />}
          <TurnOn />
        </>
      )}
      <BackupList busy={busy} />
    </>
  );
};

const CopyEntry: React.FC<{ copy: LocalCopy; busy: boolean }> = ({
  copy,
  busy,
}) => {
  const queryClient = useQueryClient();
  // the app restarts when it worked
  const use = useAimeAction(async () => {
    await flushAllDrafts();
    await unwrap(commands.backupUseCopy(copy.name));
  });
  const remove = useAimeAction(async () => {
    await unwrap(commands.backupDeleteCopy(copy.name));
    await queryClient.invalidateQueries({ queryKey: qk.backup });
  });
  const downloaded = copy.kind === "Downloaded";

  return (
    <li className="flex flex-col gap-2 border-b py-3">
      <div className="flex flex-col">
        <span className="font-medium">
          {downloaded
            ? `Backup from ${formatUnixTime(copy.created_at)}`
            : `Your mail until ${formatUnixTime(copy.created_at)}`}
        </span>
        <span className="text-xs text-muted-foreground">
          {formatSize(copy.size_bytes)},{" "}
          {downloaded
            ? "downloaded and checked"
            : "kept when other mail took its place"}
        </span>
      </div>
      <div className="flex flex-wrap items-center gap-3">
        <ConfirmButton
          label={downloaded ? "Restore" : "Go back"}
          question="The app restarts with this mail. What you have now is kept here."
          disabled={busy || use.disabled}
          onConfirm={use.run}
        />
        <ConfirmButton
          label="Delete"
          question="This cannot be undone."
          disabled={busy || remove.disabled}
          onConfirm={remove.run}
        />
      </div>
      <AimeErrorText error={use.error ?? remove.error} />
    </li>
  );
};

/** Works without a login: the mail from before a restore belongs to this device */
const CopiesOnDevice: React.FC = () => {
  const status = useBackupStatus();
  if (!status.data) return null;
  const { activity, copies } = status.data;

  return (
    <>
      <Activity activity={activity} />
      {copies.length > 0 && (
        <>
          <span className="text-xl font-heading">On this device</span>
          <p className="text-sm text-muted-foreground">
            If you restore a backup from another device, log in to Google again
            afterwards to see its mail.
          </p>
          <ul className="flex flex-col">
            {copies.map((copy) => (
              <CopyEntry
                copy={copy}
                busy={activity.kind === "Running"}
                key={copy.name}
              />
            ))}
          </ul>
        </>
      )}
    </>
  );
};

const BackupSection: React.FC = () => (
  <section className="flex w-full flex-col gap-3">
    <h1 className="mb-3 font-heading text-2xl font-medium">Backup</h1>
    <CopiesOnDevice />
    <AimeGate>
      <MailBackup />
    </AimeGate>
  </section>
);

export default BackupSection;
