import { useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { commands } from "@/bindings";
import AimeErrorText from "@/components/AimeErrorText";
import BrowserWait from "@/components/BrowserWait";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardFooter,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import {
  aimeQueries,
  isPasswordLongEnough,
  MIN_PASSWORD_LENGTH,
} from "@/lib/aime";
import { useAuthStore } from "@/lib/AuthStore";
import { unwrap } from "@/lib/drafts";
import { useAimeAction } from "@/lib/useAimeAction";

type Mode = "password" | "signUp" | "token";

const MODES: Record<Mode, { title: string; submit: string; pending: string }> =
  {
    password: { title: "Login", submit: "Log in", pending: "Logging in…" },
    signUp: {
      title: "Create account",
      submit: "Create account",
      pending: "Creating account…",
    },
    token: {
      title: "Login with a token",
      submit: "Log in",
      pending: "Logging in…",
    },
  };

const AimeLogin: React.FC = () => {
  const [mode, setMode] = useState<Mode>("password");
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [repeated, setRepeated] = useState("");
  const [token, setToken] = useState("");
  const [problem, setProblem] = useState<string | null>(null);

  const notice = useAuthStore((state) => state.notice);
  const logIn = useAuthStore((state) => state.logIn);

  const submit = useAimeAction(async () => {
    if (mode === "token") return logIn({ kind: "EnrollmentToken", token });
    if (mode === "signUp") {
      await unwrap(commands.aimeSignUp(email, password));
      // the account exists now, so trying again after a failed login must not create it again
      setMode("password");
    }
    return logIn({ kind: "Password", email, password });
  });

  const { data: passkeysOffered } = useQuery(aimeQueries.passkeysOffered);
  const passkey = useAimeAction(() => logIn({ kind: "Passkey" }));

  const switchTo = (next: Mode) => {
    setMode(next);
    setProblem(null);
    submit.reset();
    passkey.reset();
  };

  const onSubmit = (event: FormEvent) => {
    event.preventDefault();
    if (submit.disabled) return;
    if (mode === "signUp" && !isPasswordLongEnough(password))
      return setProblem(
        `The password needs at least ${MIN_PASSWORD_LENGTH} characters.`,
      );
    if (mode === "signUp" && password !== repeated)
      return setProblem("The passwords are not the same.");
    setProblem(null);
    submit.run();
  };

  const text = MODES[mode];

  return (
    <Card className="w-full max-w-sm">
      <CardHeader>
        <CardTitle className="text-2xl">{text.title}</CardTitle>
        <CardDescription>
          {mode === "token"
            ? "Create a token under Settings, Devices on a device that is already logged in."
            : "Your mail works without an aime account. Features that run on the aime server need one."}
        </CardDescription>
      </CardHeader>
      <CardContent>
        <form className="flex flex-col gap-3" onSubmit={onSubmit}>
          {notice && (
            <p role="status" className="text-sm">
              {notice}
            </p>
          )}
          {mode === "token" ? (
            <label className="flex flex-col gap-1">
              Token
              <Input
                required
                autoComplete="off"
                spellCheck={false}
                value={token}
                onChange={(e) => setToken(e.target.value)}
              />
            </label>
          ) : (
            <>
              <label className="flex flex-col gap-1">
                Email
                <Input
                  required
                  type="email"
                  autoComplete="username"
                  value={email}
                  onChange={(e) => setEmail(e.target.value)}
                />
              </label>
              <label className="flex flex-col gap-1">
                Password
                <Input
                  required
                  type="password"
                  autoComplete={
                    mode === "signUp" ? "new-password" : "current-password"
                  }
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                />
              </label>
            </>
          )}
          {mode === "signUp" && (
            <>
              <label className="flex flex-col gap-1">
                Repeat password
                <Input
                  required
                  type="password"
                  autoComplete="new-password"
                  value={repeated}
                  onChange={(e) => setRepeated(e.target.value)}
                />
              </label>
              <p className="text-xs text-muted-foreground">
                At least {MIN_PASSWORD_LENGTH} characters. A forgotten password
                cannot be reset, so keep it somewhere safe.
              </p>
            </>
          )}
          {problem ? (
            <p role="alert" className="text-sm text-destructive">
              {problem}
            </p>
          ) : (
            <AimeErrorText
              error={submit.error}
              waitSecs={submit.waitSecs}
              wrongPassword="Wrong email or password."
            />
          )}
          <Button type="submit" disabled={submit.disabled || passkey.isPending}>
            {submit.isPending ? text.pending : text.submit}
          </Button>
        </form>
        {mode === "password" && passkeysOffered && (
          <div className="flex flex-col gap-3 pt-3">
            {passkey.isPending ? (
              <BrowserWait />
            ) : (
              <Button
                variant="outline"
                disabled={passkey.disabled || submit.isPending}
                onClick={passkey.run}
              >
                Log in with a passkey
              </Button>
            )}
            <AimeErrorText error={passkey.error} waitSecs={passkey.waitSecs} />
          </div>
        )}
      </CardContent>
      <CardFooter className="flex-wrap gap-x-4">
        {(["password", "signUp", "token"] as const)
          .filter((it) => it !== mode)
          .map((it) => (
            <Button
              key={it}
              variant="link"
              className="px-0"
              disabled={submit.isPending || passkey.isPending}
              onClick={() => switchTo(it)}
            >
              {it === "password" ? "Login with password" : MODES[it].title}
            </Button>
          ))}
      </CardFooter>
    </Card>
  );
};

export default AimeLogin;
