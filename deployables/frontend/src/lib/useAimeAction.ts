import { useEffect, useState } from "react";
import { useMutation } from "@tanstack/react-query";
import { retryAfterSecs } from "./aime";

/** A call to the aime server from a form or button, with the time to wait after a rate limit */
export function useAimeAction<TData>(action: () => Promise<TData>) {
  const [retryAt, setRetryAt] = useState(0);
  const [now, setNow] = useState(0);

  const { mutate, reset, isPending, isSuccess, error, data } = useMutation({
    mutationFn: action,
    // the default waits until the browser is online again instead of failing
    networkMode: "always",
    // results can hold credentials, do not keep them in the cache
    gcTime: 0,
    onError: (e) => {
      const failedAt = Date.now();
      setNow(failedAt);
      setRetryAt(failedAt + (retryAfterSecs(e) ?? 0) * 1000);
    },
  });

  const waitSecs = Math.max(0, Math.ceil((retryAt - now) / 1000));

  useEffect(() => {
    if (waitSecs === 0) return;
    const timer = setTimeout(() => setNow(Date.now()), 1000);
    return () => clearTimeout(timer);
  }, [waitSecs, now]);

  return {
    run: () => mutate(),
    reset,
    isPending,
    isSuccess,
    error,
    data,
    waitSecs,
    /** for the button that starts it */
    disabled: isPending || waitSecs > 0,
  };
}
