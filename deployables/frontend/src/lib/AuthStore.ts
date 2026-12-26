import { create } from "zustand";
import { commands, events, type AimeAuth, type LoginMethod } from "@/bindings";
import { aimeErrorMessage } from "./aime";
import { unwrap } from "./drafts";

type AuthStoreState = {
  /** loading: the stored login was not read yet, unavailable: reading it failed */
  status: "loading" | "loggedOut" | "loggedIn" | "unavailable";
  /** can be missing while logged in, see AimeAuth */
  email: string | null;
  /** what the user should know about a logout or a login that could not be read */
  notice: string | null;
};

type AuthStoreActions = {
  /** follows the login state of the rust side, returns the cleanup */
  connect: () => () => void;
  restore: () => Promise<void>;
  logIn: (method: LoginMethod) => Promise<void>;
  logOut: () => Promise<void>;
  logOutEverywhere: () => Promise<void>;
  deleteAccount: (password: string) => Promise<void>;
};

type AuthStore = AuthStoreState & AuthStoreActions;

const deviceRemoved =
  "This device was removed from your account. Log in to use it again.";
const deviceLeftBehind =
  "You are logged out, but the server could not be reached. This device stays on your account until you remove it under Devices.";

/// The login itself lives on the rust side, this only mirrors it for the ui
export const useAuthStore = create<AuthStore>()((set, get) => {
  const apply = (auth: AimeAuth) => {
    if (auth.status === "LoggedIn")
      set({ status: "loggedIn", email: auth.email, notice: null });
    else if (auth.device_removed)
      set({ status: "loggedOut", email: null, notice: deviceRemoved });
    else set({ status: "loggedOut", email: null });
  };

  const afterLogOut = async ({
    device_removed,
  }: {
    device_removed: boolean;
  }) => {
    // a slow server leaves time to log in again before the logout is through, so ask
    await get().restore();
    if (!device_removed && get().status === "loggedOut")
      set({ notice: deviceLeftBehind });
  };

  return {
    status: "loading",
    email: null,
    notice: null,

    connect: () => {
      const unlisten = events.aimeAuth.listen((ev) => apply(ev.payload));
      void get().restore();
      return () => void unlisten.then((f) => f());
    },

    restore: async () => {
      try {
        apply(await unwrap(commands.aimeAuth()));
      } catch (e) {
        set({ status: "unavailable", notice: aimeErrorMessage(e) });
      }
    },

    logIn: async (method) => apply(await unwrap(commands.aimeLogIn(method))),
    logOut: async () => {
      try {
        await afterLogOut(await unwrap(commands.aimeLogOut()));
      } catch (e) {
        // the menu that starts it is gone by now, so say it above the login
        set({ notice: aimeErrorMessage(e) });
        throw e;
      }
    },
    logOutEverywhere: async () =>
      afterLogOut(await unwrap(commands.aimeLogOutEverywhere())),

    deleteAccount: async (password) => {
      await unwrap(commands.aimeDeleteAccount(password));
      apply({ status: "LoggedOut", device_removed: false });
      set({ notice: "Your account was deleted." });
    },
  };
});
