// The browser half of a passkey login or a new passkey, see passkeys.go. The link carries a ticket
// behind the #, the app that opened it waits on 127.0.0.1 for the code.
"use strict";

const ticket = location.hash.slice(1);
const show = (id, text) => {
  const element = document.getElementById(id);
  if (text) element.textContent = text;
  element.hidden = false;
};
const button = document.getElementById("continue");

// by hand and not with toJSON(): some password managers answer with objects that do not have it
const toBytes = (text) =>
  Uint8Array.from(atob(text.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0));
const toText = (buffer) =>
  btoa(Array.from(new Uint8Array(buffer), (byte) => String.fromCharCode(byte)).join(""))
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/, "");

async function post(path, body) {
  const response = await fetch("/v1/passkey/" + path, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ ticket, ...body }),
  });
  const answer = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(answer.error || "the server answered " + response.status);
  return answer;
}

const withBytes = (list) => (list || []).map((it) => ({ ...it, id: toBytes(it.id) }));

async function logIn(options) {
  const credential = await navigator.credentials.get({
    publicKey: { ...options, challenge: toBytes(options.challenge) },
  });
  const { clientDataJSON, authenticatorData, signature, userHandle } = credential.response;
  return encode(credential, {
    clientDataJSON: toText(clientDataJSON),
    authenticatorData: toText(authenticatorData),
    signature: toText(signature),
    userHandle: userHandle ? toText(userHandle) : undefined,
  });
}

async function create(options) {
  const credential = await navigator.credentials.create({
    publicKey: {
      ...options,
      challenge: toBytes(options.challenge),
      user: { ...options.user, id: toBytes(options.user.id) },
      excludeCredentials: withBytes(options.excludeCredentials),
    },
  });
  const { response } = credential;
  return encode(credential, {
    clientDataJSON: toText(response.clientDataJSON),
    attestationObject: toText(response.attestationObject),
    transports: response.getTransports ? response.getTransports() : [],
  });
}

const encode = (credential, response) => ({
  id: toText(credential.rawId),
  rawId: toText(credential.rawId),
  type: credential.type,
  response,
});

function explain(error) {
  switch (error.name) {
    case "NotAllowedError":
      return "This was cancelled or took too long. You can try again.";
    case "InvalidStateError":
      return "There already is a passkey for your account on this device or in this password manager.";
    case "NotSupportedError":
      return "This device cannot create the kind of passkey AIME needs. Try another one.";
    default:
      return "This did not work: " + error.message;
  }
}

async function start() {
  if (!window.PublicKeyCredential)
    return show("text", "This browser does not support passkeys. Use another one or log in with your password.");

  let task;
  try {
    task = await post("options");
  } catch (error) {
    return show("text", "Cannot continue: " + error.message + ". Go back to the AIME app and start again.");
  }

  const isNew = Boolean(task.email);
  show("title", isNew ? "Add a passkey to AIME" : "Log in to AIME");
  show(
    "text",
    isNew ? "For the account " + task.email + "." : "The AIME app wants to log in with your passkey.",
  );
  show("warning");
  button.hidden = false;

  button.addEventListener("click", async () => {
    button.disabled = true;
    show("status", "Waiting for your passkey…");
    let credential;
    try {
      credential = await (isNew ? create(task.options) : logIn(task.options));
    } catch (error) {
      // nothing was sent yet, so the challenge is still good
      show("status", explain(error));
      button.disabled = false;
      return;
    }
    try {
      const { redirect } = await post("finish", { credential });
      show("status", "Done, going back to the AIME app…");
      // a navigation and not a fetch: browsers do not let a website call programs on this computer
      location.replace(redirect);
    } catch (error) {
      button.hidden = true;
      show("status", "Failed: " + error.message + ". Go back to the AIME app and start again.");
    }
  });
}

start();
