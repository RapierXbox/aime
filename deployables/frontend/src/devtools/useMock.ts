import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { commands } from "@/bindings";
import { mock, type MockPatch, type MockState } from "./api";
import { syncInApp } from "./appSync";

/** Lets the app sync the mocked account, like its own sync button does. */
export async function syncApp(email: string) {
  const accounts = await commands.emailListAccounts();
  const account =
    accounts.status === "ok" && accounts.data.find((a) => a.name === email);
  if (account) await syncInApp(account.id);
}

export function useMock() {
  const queryClient = useQueryClient();
  const [autoSync, setAutoSync] = useState(true);

  const state = useQuery({ queryKey: ["state"], queryFn: mock.state });
  const installed = state.data?.installed ?? false;
  const people = useQuery({
    queryKey: ["people"],
    queryFn: mock.people,
    enabled: installed,
    staleTime: Infinity,
  });
  const person = state.data?.person;
  const timeline = useQuery({
    queryKey: ["timeline", person],
    queryFn: mock.timeline,
    enabled: !!person,
  });

  /** Whether the app would notice that the clock moved. */
  const mailChanged = (from: number, to: number) =>
    to < from || !!timeline.data?.some(({ time }) => time > from && time <= to);

  const patch = useMutation({
    mutationFn: (change: MockPatch) => mock.patch(change),
    onSuccess: (next, change) => {
      const before = queryClient.getQueryData<MockState>(["state"]);
      queryClient.setQueryData(["state"], next);
      const sync =
        change.expireHistory ||
        (before && mailChanged(before.clock, next.clock));
      if (autoSync && sync && next.email) void syncApp(next.email);
    },
  });

  /** Gives the app a fresh account with the mailbox of `person`. */
  const connect = useMutation({
    mutationFn: async (person: string) => {
      const next = await mock.patch({ person });
      queryClient.setQueryData(["state"], next);
      const result = await commands.devSetMailbox(person);
      if (result.status === "error")
        throw new Error(`The app refused: ${JSON.stringify(result.error)}`);
      if (next.email) void syncApp(next.email);
    },
  });

  return {
    state: state.data,
    people: people.data ?? [],
    timeline: timeline.data ?? [],
    loading: state.isPending || (installed && people.isPending),
    error:
      connect.error ??
      patch.error ??
      state.error ??
      people.error ??
      timeline.error,
    patch: patch.mutate,
    connect: connect.mutate,
    connecting: connect.isPending,
    autoSync,
    setAutoSync,
  };
}
