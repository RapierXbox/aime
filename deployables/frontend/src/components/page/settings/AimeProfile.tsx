import { useQuery } from "@tanstack/react-query";
import type { AimeUsageRow } from "@/bindings";
import AimeErrorText from "@/components/AimeErrorText";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { aimeQueries, formatCredits, USAGE_DAYS } from "@/lib/aime";
import { useAuthStore } from "@/lib/AuthStore";
import { requestLogOut } from "@/lib/logOut";
import { useAimeAction } from "@/lib/useAimeAction";
import QueryError from "./QueryError";

const USAGE_KINDS: Record<string, string> = {
  embed: "Embedding",
  rerank: "Reranking",
  storage: "Backup storage",
  llm: "Language model",
};

const number = new Intl.NumberFormat();

const UsageTable: React.FC<{ rows: AimeUsageRow[]; totalCost: number }> = ({
  rows,
  totalCost,
}) => (
  <table className="w-full text-left text-sm">
    <thead className="text-muted-foreground">
      <tr>
        <th className="font-normal py-1">Kind</th>
        <th className="font-normal">Model</th>
        <th className="font-normal text-right">Calls</th>
        <th className="font-normal text-right">Amount</th>
        <th className="font-normal text-right">Credits</th>
      </tr>
    </thead>
    <tbody>
      {rows.map((row) => (
        <tr key={`${row.kind}:${row.model}:${row.unit}`}>
          <td className="py-1">{USAGE_KINDS[row.kind] ?? row.kind}</td>
          <td>{row.model}</td>
          <td className="text-right">{number.format(row.calls)}</td>
          <td className="text-right">
            {number.format(row.quantity)} {row.unit.replace("_", " ")}
          </td>
          <td className="text-right">{formatCredits(row.cost_microcredits)}</td>
        </tr>
      ))}
      <tr className="border-t font-medium">
        <td className="py-1" colSpan={4}>
          Total
        </td>
        <td className="text-right">{formatCredits(totalCost)}</td>
      </tr>
    </tbody>
  </table>
);

/** Who is logged in to aime, with balance and usage */
const AimeProfile: React.FC = () => {
  const storedEmail = useAuthStore((state) => state.email);
  const account = useQuery(aimeQueries.account);
  const usage = useQuery(aimeQueries.usage);
  const logOut = useAimeAction(() => requestLogOut("device"));

  const email = account.data?.email ?? storedEmail ?? "aime account";

  return (
    <>
      <div className="flex items-center">
        <div
          id="user-avatar"
          className="h-16 w-16 rounded-full bg-muted
                 text-muted-foreground flex items-center justify-center
                 outline outline-border text-2xl"
        >
          {email.substring(0, 2).toLocaleUpperCase()}
        </div>
        <div className="flex flex-col ml-4 gap-1 mr-auto">
          <span className="font-medium">{email}</span>
          {account.data && (
            <span className="text-sm text-muted-foreground">
              Since {new Date(account.data.created_at).toLocaleDateString()}
            </span>
          )}
        </div>
        <Button
          variant="outline"
          disabled={logOut.disabled}
          onClick={logOut.run}
        >
          {logOut.isPending ? "Logging out…" : "Log out"}
        </Button>
      </div>
      <AimeErrorText error={logOut.error} />

      <span className="text-xl font-heading">Balance</span>
      {account.isPending && <Skeleton className="h-6 w-32" />}
      <QueryError
        query={account}
        onRetry={() => {
          void account.refetch();
          // its error is not shown while this one is
          if (usage.error) void usage.refetch();
        }}
      />
      {account.data && (
        <span>{formatCredits(account.data.balance_microcredits)} credits</span>
      )}

      <span className="text-xl font-heading">
        Usage in the last {USAGE_DAYS} days
      </span>
      {usage.isPending && <Skeleton className="h-6 w-full" />}
      {/* both fail for the same reason most of the time, one message is enough then */}
      {!account.error && <QueryError query={usage} />}
      {usage.data &&
        (usage.data.rows.length === 0 ? (
          <span className="text-sm text-muted-foreground">
            Nothing used yet
          </span>
        ) : (
          <UsageTable
            rows={usage.data.rows}
            totalCost={usage.data.total.cost_microcredits}
          />
        ))}
    </>
  );
};

export default AimeProfile;
