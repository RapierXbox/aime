//! Sign in with ChatGPT, for people who would rather use their subscription than an api key
//!
//! This is the route OpenAI offers to apps (https://developers.openai.com/siwc). The app registers
//! itself with the first login and gets its own client id. The calls are the ones of the normal api
//! (wire/responses.rs), paid with the usage of the plan. Tokens stay on this device, the terms do not
//! allow to share them with a server.

use std::sync::Mutex;

use base64::{prelude::BASE64_URL_SAFE_NO_PAD, Engine};
use log::{error, warn};
use oauth2::{CsrfToken, PkceCodeChallenge};
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::Url;
use tokio::sync::Notify;

use super::{provider::Secrets, AiError};
use crate::loopback::{Loopback, CALLBACK};

const ISSUER: &str = "https://auth.openai.com";
const RESOURCE: &str = "https://api.openai.com/v1";
/// Asks for a client id of our own
const FIRST_CLIENT: &str = "dynamic_agent_client";
/// Without this one the user is only signed in and calls are refused
const USE_PLAN: &str = "chatgpt.tokens.use.direct";
/// The name of the entry in the keyring, the same as of the provider
const SECRET: &str = "ChatGpt";
/// A call must not start with a token that runs out on the way
const MARGIN_SECS: i64 = 120;

type Result<T> = std::result::Result<T, AiError>;

pub struct ChatGpt {
    http: Client,
    secrets: Secrets,
    issuer: String,
    open: fn(&str) -> std::io::Result<()>,
    /// ends the wait for the browser
    cancel: Notify,
    access: Mutex<Option<Access>>,
    /// a refresh token works once, two at the same time would end the login
    refresh: tokio::sync::Mutex<()>,
}

#[derive(Clone)]
struct Access {
    token: String,
    expires_at: i64,
}

/// What is in the keyring. Host and client stay after a logout, otherwise every login would register
/// another app at OpenAI.
// no Debug: the token is a credential
#[derive(Serialize, Deserialize)]
struct Stored {
    /// random, says nothing about the device
    host_id: String,
    client_id: Option<String>,
    refresh_token: Option<String>,
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: Option<String>,
    id_token: Option<String>,
    expires_in: i64,
    #[serde(default)]
    scope: Option<String>,
}

impl ChatGpt {
    pub fn new(http: Client, secrets: Secrets) -> Self {
        Self {
            http,
            secrets,
            issuer: ISSUER.into(),
            open: |url| open::that(url),
            cancel: Notify::new(),
            access: Mutex::default(),
            refresh: tokio::sync::Mutex::default(),
        }
    }

    fn stored(&self) -> Result<Stored> {
        let stored = self.secrets.get(SECRET)?;
        Ok(stored
            .and_then(|it| serde_json::from_str(&it).ok())
            .unwrap_or_else(|| Stored {
                host_id: host_id(),
                client_id: None,
                refresh_token: None,
            }))
    }

    fn store(&self, stored: &Stored) -> Result<()> {
        let json = serde_json::to_string(stored).map_err(|_| AiError::Keyring)?;
        self.secrets.set(SECRET, &json)
    }

    pub fn logged_in(&self) -> Result<bool> {
        Ok(self.stored()?.refresh_token.is_some())
    }

    pub fn cancel(&self) {
        self.cancel.notify_waiters();
    }

    pub async fn log_in(&self) -> Result<()> {
        self.cancel(); // the page of an earlier try has nobody to go back to
        let cancelled = self.cancel.notified();
        tokio::select! {
            result = self.browser_login() => result,
            () = cancelled => Err(AiError::Cancelled),
        }
    }

    async fn browser_login(&self) -> Result<()> {
        let loopback = Loopback::bind().await.map_err(|e| {
            error!("could not listen for the browser: {e}");
            AiError::Browser
        })?;
        let redirect_uri = format!("http://127.0.0.1:{}{CALLBACK}", loopback.addr().port());
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let (state, nonce) = (CsrfToken::new_random(), CsrfToken::new_random());
        let stored = self.stored()?;
        self.store(&stored)?; // the host id has to survive a login that is not finished

        let mut url = Url::parse(&format!("{}/api/accounts/authorize", self.issuer))
            .map_err(|_| AiError::Browser)?;
        url.query_pairs_mut()
            .append_pair(
                "client_id",
                stored.client_id.as_deref().unwrap_or(FIRST_CLIENT),
            )
            .append_pair("ext_agent_host_id", &stored.host_id)
            .append_pair("response_type", "code")
            .append_pair("redirect_uri", &redirect_uri)
            .append_pair(
                "scope",
                &format!("openid profile email offline_access resource.invoke {USE_PLAN}"),
            )
            .append_pair("resource", RESOURCE)
            .append_pair("state", state.secret())
            .append_pair("nonce", nonce.secret())
            .append_pair("code_challenge", challenge.as_str())
            .append_pair("code_challenge_method", "S256");
        if stored.client_id.is_none() {
            url.query_pairs_mut().append_pair("agent_name_hint", "AIME");
        }
        (self.open)(url.as_str()).map_err(|e| {
            error!("could not open the browser: {e}");
            AiError::Browser
        })?;

        let mut answer = loopback
            .answer(&state)
            .await
            .ok_or(AiError::BrowserTimeout)?;
        // a chat could have got a new token in the meantime, and must not get one now
        let _one = self.refresh.lock().await;
        let mut stored = self.stored()?;
        let Some(code) = answer.remove("code") else {
            // the user said no
            return Err(AiError::Cancelled);
        };
        let client_id = match (stored.client_id.take(), answer.remove("client_id")) {
            (Some(ours), Some(other)) if ours != other => return Err(AiError::BadAnswer),
            (Some(ours), _) => ours,
            (None, Some(issued)) => issued,
            (None, None) => return Err(AiError::BadAnswer),
        };
        // before the exchange, so a failed one does not register the app again
        stored.client_id = Some(client_id.clone());
        self.store(&stored)?;

        let tokens = self
            .tokens(&[
                ("grant_type", "authorization_code"),
                ("client_id", &client_id),
                ("code", &code),
                ("code_verifier", verifier.secret()),
                ("redirect_uri", &redirect_uri),
                ("resource", RESOURCE),
            ])
            .await?;
        let id_token = tokens.id_token.as_deref().ok_or(AiError::BadAnswer)?;
        self.check(id_token, &client_id, nonce.secret())?;
        if !tokens
            .scope
            .as_deref()
            .unwrap_or_default()
            .split(' ')
            .any(|it| it == USE_PLAN)
        {
            return Err(AiError::PlanNotEligible);
        }
        stored.refresh_token = Some(tokens.refresh_token.clone().ok_or(AiError::BadAnswer)?);
        self.store(&stored)?;
        self.remember(&tokens);
        Ok(())
    }

    /// The token comes straight from the issuer over tls, which stands in for its signature
    /// (OpenID Connect Core 3.1.3.7)
    fn check(&self, id_token: &str, client_id: &str, nonce: &str) -> Result<()> {
        let claims = id_token
            .split('.')
            .nth(1)
            .and_then(|it| BASE64_URL_SAFE_NO_PAD.decode(it).ok())
            .and_then(|it| serde_json::from_slice::<Value>(&it).ok())
            .ok_or(AiError::BadAnswer)?;
        let for_us = match &claims["aud"] {
            Value::Array(all) => all.iter().any(|it| it == client_id),
            one => one == client_id,
        };
        let valid = claims["iss"] == self.issuer.as_str()
            && for_us
            && claims["nonce"] == nonce
            && claims["exp"].as_i64().is_some_and(|it| it > now());
        match valid {
            true => Ok(()),
            false => {
                warn!("the login at OpenAI was not meant for this app");
                Err(AiError::BadAnswer)
            }
        }
    }

    fn remember(&self, tokens: &Tokens) {
        *self.access.lock().unwrap() = Some(Access {
            token: tokens.access_token.clone(),
            expires_at: now() + tokens.expires_in,
        });
    }

    fn current(&self) -> Option<String> {
        let access = self.access.lock().unwrap();
        let access = access
            .as_ref()
            .filter(|it| it.expires_at - MARGIN_SECS > now());
        access.map(|it| it.token.clone())
    }

    /// For the next call
    pub async fn token(&self) -> Result<String> {
        if let Some(token) = self.current() {
            return Ok(token);
        }
        let _one = self.refresh.lock().await;
        if let Some(token) = self.current() {
            return Ok(token);
        }
        let mut stored = self.stored()?;
        let (Some(client_id), Some(refresh_token)) = (&stored.client_id, &stored.refresh_token)
        else {
            return Err(AiError::LoggedOut);
        };
        let tokens = self
            .tokens(&[
                ("grant_type", "refresh_token"),
                ("client_id", client_id),
                ("refresh_token", refresh_token),
                ("resource", RESOURCE),
            ])
            .await;
        match tokens {
            Ok(tokens) => {
                if let Some(next) = &tokens.refresh_token {
                    stored.refresh_token = Some(next.clone());
                    self.store(&stored)?;
                }
                let token = tokens.access_token.clone();
                self.remember(&tokens);
                Ok(token)
            }
            Err(AiError::LoggedOut) => {
                stored.refresh_token = None;
                self.store(&stored)?;
                Err(AiError::LoggedOut)
            }
            Err(e) => Err(e),
        }
    }

    pub async fn log_out(&self) -> Result<()> {
        let _one = self.refresh.lock().await;
        let mut stored = self.stored()?;
        *self.access.lock().unwrap() = None;
        let token = stored.refresh_token.take();
        self.store(&stored)?;
        if let (Some(token), Some(client_id)) = (token, &stored.client_id) {
            let form = [
                ("token", token.as_str()),
                ("token_type_hint", "refresh_token"),
                ("client_id", client_id),
            ];
            let url = format!("{}/api/accounts/oauth/revoke", self.issuer);
            // it is gone from here either way, and runs out by itself
            if self.http.post(url).form(&form).send().await.is_err() {
                warn!("could not tell OpenAI about the logout");
            }
        }
        Ok(())
    }

    async fn tokens(&self, form: &[(&str, &str)]) -> Result<Tokens> {
        let url = format!("{}/api/accounts/oauth/token", self.issuer);
        let response = self.http.post(url).form(form).send().await.map_err(|e| {
            warn!("no answer from the login of OpenAI: {}", e.without_url());
            AiError::Unreachable
        })?;
        let status = response.status();
        if status.is_success() {
            return response.json().await.map_err(|_| AiError::BadAnswer);
        }
        // the body can repeat what was sent, so only the code of the error is looked at
        let body: Value = response.json().await.unwrap_or_default();
        let code = body["error"]
            .as_str()
            .or(body["error"]["code"].as_str())
            .unwrap_or_default();
        warn!("the login of OpenAI answered {status}");
        Err(match status {
            _ if is_over(code) => AiError::LoggedOut,
            StatusCode::TOO_MANY_REQUESTS => AiError::RateLimited {
                retry_after_secs: None,
            },
            it if it.is_server_error() => AiError::Busy,
            _ => AiError::Provider {
                status: Some(status.as_u16()),
                message: String::new(),
            },
        })
    }
}

/// Only a new login helps
fn is_over(code: &str) -> bool {
    matches!(
        code,
        "invalid_grant"
            | "invalid_refresh_token"
            | "token_expired"
            | "refresh_token_expired"
            | "refresh_token_invalidated"
            | "refresh_token_reused"
    )
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// A random uuid (version 4)
fn host_id() -> String {
    let bits = rand::random::<u128>() & !(0xf << 76) & !(0x3 << 62) | (0x4 << 76) | (0x2 << 62);
    let hex = format!("{bits:032x}");
    format!(
        "urn:uuid:{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashMap,
        sync::{
            atomic::{AtomicU32, Ordering::SeqCst},
            Arc, OnceLock,
        },
    };

    use axum::{routing::post, Json, Router};
    use oauth2::url::form_urlencoded;
    use serde_json::json;
    use tokio::net::TcpListener;

    use super::*;

    /// The browser of the test: goes straight back with a code
    fn browser(url: &str) -> std::io::Result<()> {
        let url = Url::parse(url).unwrap();
        let query: HashMap<String, String> = url.query_pairs().into_owned().collect();
        assert!(query["ext_agent_host_id"].starts_with("urn:uuid:"));
        NONCE.set(query["nonce"].clone()).unwrap();
        assert_eq!(query["client_id"], FIRST_CLIENT);
        let back = format!(
            "{}?state={}&code=c&client_id=oaiapp_1",
            query["redirect_uri"], query["state"]
        );
        tokio::spawn(async move { reqwest::get(back).await });
        Ok(())
    }
    static NONCE: OnceLock<String> = OnceLock::new();

    #[tokio::test]
    async fn a_login_is_kept_renewed_once_and_ends_when_openai_says_so() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let issuer = format!("http://{}", listener.local_addr().unwrap());
        let refreshed = Arc::new(AtomicU32::new(0));
        let (count, iss) = (refreshed.clone(), issuer.clone());
        let token = move |body: String| {
            let form: HashMap<_, _> = form_urlencoded::parse(body.as_bytes())
                .into_owned()
                .collect();
            let (count, iss) = (count.clone(), iss.clone());
            async move {
                assert_eq!(form["client_id"], "oaiapp_1");
                if form["grant_type"] == "authorization_code" {
                    assert!(form["code_verifier"].len() >= 43);
                    let claims = json!({ "iss": iss, "aud": "oaiapp_1", "nonce": NONCE.get(), "exp": now() + 60 });
                    let id_token =
                        format!("h.{}.s", BASE64_URL_SAFE_NO_PAD.encode(claims.to_string()));
                    return Ok(Json(json!({
                        "access_token": "a0", "refresh_token": "r0", "id_token": id_token,
                        // runs out at once
                        "expires_in": 1, "scope": format!("openid {USE_PLAN}"),
                    })));
                }
                match count.fetch_add(1, SeqCst) {
                    0 => {
                        assert_eq!(form["refresh_token"], "r0");
                        Ok(Json(
                            json!({ "access_token": "a1", "refresh_token": "r1", "expires_in": 3600 }),
                        ))
                    }
                    _ => Err((
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "error": "invalid_grant" })),
                    )),
                }
            }
        };
        let app = Router::new().route("/api/accounts/oauth/token", post(token));
        tokio::spawn(async move { axum::serve(listener, app).await });

        let mut chatgpt = ChatGpt::new(Client::new(), Secrets::Memory(Default::default()));
        chatgpt.issuer = issuer;
        chatgpt.open = browser;
        assert_eq!(chatgpt.token().await, Err(AiError::LoggedOut));
        chatgpt.log_in().await.unwrap();
        assert!(chatgpt.logged_in().unwrap());

        let (one, two) = tokio::join!(chatgpt.token(), chatgpt.token());
        assert_eq!((one.unwrap(), two.unwrap()), ("a1".into(), "a1".into()));
        assert_eq!(refreshed.load(SeqCst), 1);

        *chatgpt.access.lock().unwrap() = None;
        assert_eq!(chatgpt.token().await, Err(AiError::LoggedOut));
        assert!(!chatgpt.logged_in().unwrap());
        // the next login is the same app
        assert_eq!(
            chatgpt.stored().unwrap().client_id.as_deref(),
            Some("oaiapp_1")
        );
    }

    #[test]
    fn a_login_for_somebody_else_is_refused() {
        let chatgpt = ChatGpt::new(Client::new(), Secrets::Memory(Default::default()));
        let token =
            |claims: Value| format!("h.{}.s", BASE64_URL_SAFE_NO_PAD.encode(claims.to_string()));
        let claims = json!({ "iss": ISSUER, "aud": ["us"], "nonce": "n", "exp": now() + 60 });
        assert!(chatgpt.check(&token(claims.clone()), "us", "n").is_ok());
        for (key, wrong) in [
            ("iss", json!("x")),
            ("aud", json!("them")),
            ("nonce", json!("o")),
            ("exp", json!(1)),
        ] {
            let mut claims = claims.clone();
            claims[key] = wrong;
            assert!(chatgpt.check(&token(claims), "us", "n").is_err(), "{key}");
        }
        assert!(chatgpt.check("nonsense", "us", "n").is_err());
    }

    #[test]
    fn the_host_id_is_a_random_uuid() {
        let id = host_id();
        assert_eq!(id.len(), "urn:uuid:".len() + 36);
        assert_eq!(&id[23..24], "4", "{id}");
        assert!("89ab".contains(&id[28..29]), "{id}");
        assert_ne!(id, host_id());
    }
}
