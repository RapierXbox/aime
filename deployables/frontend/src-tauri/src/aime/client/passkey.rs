//! Login with a passkey, and the passkeys of the account
//!
//! A passkey belongs to the domain of the server and browsers use it nowhere else, so not in this
//! app. The app opens a page of the server in the system browser instead (see passkeys.go in the
//! backend) and gets a code back over the loopback address. The code only works together with the
//! verifier, which stays in this process.

use std::io;

use log::{error, warn};
use oauth2::{CsrfToken, PkceCodeChallenge};
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::Url;
use tokio::sync::Notify;

use super::{AimeClient, Result};
use crate::{
    aime::{
        api::{json, ApiError},
        AimeError, AimePasskey, EnrollmentToken,
    },
    loopback::Loopback,
};

pub struct Browser {
    pub open: Box<dyn Fn(&str) -> io::Result<()> + Send + Sync>,
    /// ends the wait for the page
    cancel: Notify,
}

impl Default for Browser {
    fn default() -> Self {
        Self {
            open: Box::new(|url| open::that(url)),
            cancel: Notify::new(),
        }
    }
}

/// What the browser brought back, as the server wants it
struct Approval {
    code: String,
    verifier: String,
}

impl AimeClient {
    /// The server can have passkeys turned off, it is by default
    pub async fn passkeys_offered(&self) -> Result<bool> {
        match self.api.call(Method::GET, "/v1/passkey", None, None).await {
            Ok(_) => Ok(true),
            Err(ApiError::Status { code, .. }) if code == StatusCode::NOT_FOUND => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// Asks for a passkey in the browser, the enrollment token is for the account it belongs to
    pub(super) async fn passkey_token(&self) -> Result<String> {
        let approval = self
            .in_browser(async |body| {
                let path = "/v1/auth/passkey/begin";
                Ok(self.api.call(Method::POST, path, None, Some(&body)).await?)
            })
            .await?;
        let body = json!({ "code": approval.code, "code_verifier": approval.verifier });
        let response = self
            .api
            .call(Method::POST, "/v1/auth/passkey/redeem", None, Some(&body))
            .await
            .map_err(|e| match e.into() {
                AimeError::WrongPassword => AimeError::PasskeyRefused, // just a 401
                e => e,
            })?;
        Ok(json::<EnrollmentToken>(response).await?.enrollment_token)
    }

    pub async fn add_passkey(&self, name: &str, password: &str) -> Result<()> {
        let approval = self
            .in_browser(async |mut body| {
                body["password"] = password.into();
                self.authed(Method::POST, "/v1/passkeys/begin", Some(body))
                    .await
            })
            .await?;
        let body =
            json!({ "code": approval.code, "code_verifier": approval.verifier, "name": name });
        self.authed(Method::POST, "/v1/passkeys", Some(body))
            .await?;
        Ok(())
    }

    /// Sends the user through the page of the server. `begin` asks the server for the link to it
    async fn in_browser(
        &self,
        begin: impl AsyncFnOnce(Value) -> Result<reqwest::Response>,
    ) -> Result<Approval> {
        #[derive(Deserialize)]
        struct Begin {
            url: String,
        }

        self.cancel_passkey(); // the page of an earlier try has nobody to go back to
        let cancelled = self.browser.cancel.notified();
        let trip = async {
            let loopback = Loopback::bind().await.map_err(|e| {
                error!("could not listen for the browser: {e}");
                AimeError::Browser
            })?;
            let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
            let state = CsrfToken::new_random();
            let body = json!({
                "code_challenge": challenge.as_str(),
                "redirect_port": loopback.addr().port(),
                "state": state.secret(),
            });
            let Begin { url } = json(begin(body).await?).await?;
            if !is_web_page(&url) {
                warn!("the server sent something else than a web page to open");
                return Err(AimeError::BadResponse);
            }
            (self.browser.open)(&url).map_err(|e| {
                error!("could not open the browser: {e}");
                AimeError::Browser
            })?;
            let answer = loopback.answer(&state).await;
            let mut answer = answer.ok_or(AimeError::BrowserTimeout)?;
            Ok(Approval {
                code: answer.remove("code").ok_or(AimeError::BadResponse)?,
                verifier: verifier.into_secret(),
            })
        };
        tokio::select! {
            approval = trip => approval,
            () = cancelled => Err(AimeError::Cancelled),
        }
    }

    pub fn cancel_passkey(&self) {
        self.browser.cancel.notify_waiters();
    }

    pub async fn passkeys(&self) -> Result<Vec<AimePasskey>> {
        #[derive(Deserialize)]
        struct Passkeys {
            passkeys: Vec<AimePasskey>,
        }

        let response = self.authed(Method::GET, "/v1/passkeys", None).await?;
        Ok(json::<Passkeys>(response).await?.passkeys)
    }

    pub async fn rename_passkey(&self, id: i64, name: &str) -> Result<()> {
        let path = format!("/v1/passkeys/{id}");
        self.authed(Method::PATCH, &path, Some(json!({ "name": name })))
            .await?;
        Ok(())
    }

    pub async fn delete_passkey(&self, id: i64, password: &str) -> Result<()> {
        let path = format!("/v1/passkeys/{id}");
        self.authed(Method::DELETE, &path, Some(json!({ "password": password })))
            .await?;
        Ok(())
    }
}

/// The link goes to the system, which would also start programs and open files
fn is_web_page(url: &str) -> bool {
    Url::parse(url).is_ok_and(|url| match url.scheme() {
        "https" => true,
        "http" => url.host_str() == Some("localhost"),
        _ => false,
    })
}
