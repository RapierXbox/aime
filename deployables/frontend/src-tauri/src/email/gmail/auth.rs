use std::{
    cell::RefCell,
    cmp::Ordering,
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{Arc, LazyLock, OnceLock},
    time::{Duration, SystemTime, SystemTimeError},
};

use ::tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::Mutex,
};
use google_gmail1::{api::Profile, yup_oauth2::access_token};
use log::{error, info};
use oauth2::{basic::BasicClient, EndpointSet, RefreshToken};
use oauth2::{reqwest, EndpointNotSet};
use oauth2::{
    AuthUrl, AuthorizationCode, ClientId, CsrfToken, PkceCodeChallenge, RedirectUrl, Scope,
    TokenResponse, TokenUrl,
};
use serde::Deserialize;
use tauri::{window::ProgressBarStatus::Error, AppHandle, Url};
use tauri_plugin_keyring::KeyringExt;

use crate::{
    email::{
        gmail,
        repo::{AccountConfig, EmailAccount, HistoryID},
    },
    secret_store,
};

#[cfg(not(test))]
static CLIENT_SECRET_STR: &str = include_str!("../../../google_client_secret.json");
#[cfg(test)]
static CLIENT_SECRET_STR: &str = include_str!("../../../fixtures/google_client_secret.json");
#[derive(Deserialize, Debug, Clone)]
struct ClientSecret {
    pub installed: OAuthConfig,
}

#[derive(Deserialize, Debug, Clone)]
struct OAuthConfig {
    pub client_id: String,
    pub project_id: String,
    pub auth_uri: String,
    pub token_uri: String,
    // TODO: remove
    pub auth_provider_x509_cert_url: String,
    pub client_secret: String,
    pub redirect_uris: Vec<String>,
}

static CLIENT_SECRET: LazyLock<OAuthConfig> = LazyLock::new(|| {
    serde_json::from_slice::<ClientSecret>(CLIENT_SECRET_STR.as_bytes())
        .unwrap()
        .installed
});

#[derive(Clone)]
struct TokenInfo {
    // TODO: replace with AccessToken type
    pub access_token: String,
    pub refresh_token: RefreshToken,
    pub expires_on: SystemTime,
    // todo: check if scopes are needed
    pub scopes: Vec<String>,
    // from yup_oauth2::TokenInfo, not needed?
    // pub id_token: Option<String>,
}

impl std::fmt::Debug for TokenInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenInfo")
            .field("expires_on", &self.expires_on)
            .field("scopes", &self.scopes)
            .finish_non_exhaustive()
    }
}
fn has_mail_scope(scopes: &[String]) -> bool {
    scopes.iter().any(|s| {
        s == "https://www.googleapis.com/auth/gmail.modify" || s == "https://mail.google.com/"
    })
}

#[derive(Clone, Debug)]
/// This does not do any refreshing, used for getting user Data before instantiating `Auth`
pub struct TempAuth {
    token: TokenInfo,
    client: OAuthClient,
    http_client: reqwest::Client,
}

type GetTokenOutput<'a> = Pin<
    Box<
        dyn Future<Output = Result<Option<String>, Box<dyn std::error::Error + Send + Sync>>>
            + Send
            + 'a,
    >,
>;

impl google_gmail1::common::GetToken for TempAuth {
    fn get_token<'a>(&'a self, _scopes: &'a [&str]) -> GetTokenOutput<'a> {
        Box::pin(async move {
            if !has_mail_scope(&self.token.scopes) {
                return Err(crate::AppError::EmailAuthorizationRequired.into());
            }
            Ok(Some(self.token.access_token.clone()))
        })
    }
}

impl TempAuth {
    pub async fn do_oauth2_flow(http_client: reqwest::Client) -> Result<Self, crate::AppError> {
        oauth2_flow(http_client).await
    }

    pub fn promote(self, profile: Profile) -> Auth {
        Auth {
            inner: Arc::new(Inner {
                token: Mutex::new(self.token),
                profile,
                oauth_client: self.client,
                http_client: self.http_client,
            }),
        }
    }

    pub fn scopes(&self) -> &[String] {
        &self.token.scopes
    }

    /// Refresh tokens are stored in the system keyring
    /// The service is defined by [`KEYRING_SERVICE`]
    /// The key is `gmail:refresh:{email_addr}`
    pub fn save_to_keyring(
        &self,
        app: &tauri::AppHandle,
        email_addr: &str,
    ) -> Result<(), crate::AppError> {
        secret_store::set_password(
            app,
            &secret_store::fmt_gmail_keyring_user(email_addr),
            self.token.refresh_token.secret(),
        )
    }
}

#[derive(Clone)]
pub struct Auth {
    // Auth internally refreshes the token when it expires,
    // sharing the same auth state across all threads
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Auth")
            .field("credentials", &"<redacted>")
            .field("profile", &self.inner.profile)
            .field("http_client", &"reqwest::Client")
            .finish()
    }
}

/// Manages Authorization state
/// Persists the refresh token in the keyring
#[derive(Debug)]
struct Inner {
    // Mutex since the access token may change
    token: Mutex<TokenInfo>,
    profile: Profile,
    oauth_client: OAuthClient,
    http_client: reqwest::Client,
}

impl google_gmail1::common::GetToken for Auth {
    fn get_token<'a>(&'a self, _scopes: &'a [&str]) -> GetTokenOutput<'a> {
        // TODO: check for scope match
        Box::pin(async move {
            self.ensure_refresh().await?;
            let token = self.inner.token.lock().await;
            if !has_mail_scope(&token.scopes) {
                return Err(crate::AppError::EmailAuthorizationRequired.into());
            }
            Ok(Some(token.access_token.clone()))
        })
    }
}

impl Auth {
    /// Ensures refreshed credentials are available
    async fn ensure_refresh(&self) -> Result<(), crate::AppError> {
        self.inner.enshure_refresh().await
    }

    // todo: this api should use typestate to ensure the account is a gmail account
    pub fn new(
        app: &AppHandle,
        account: EmailAccount,
        http_client: reqwest::Client,
    ) -> Result<Self, crate::AppError> {
        // load refresh token from keyring
        let res =
            secret_store::get_password(app, &secret_store::fmt_gmail_keyring_user(&account.email));

        let refresh_token = match res {
            Ok(Some(token)) => RefreshToken::new(token),
            Ok(None) | Err(_) => {
                info!("could not load {:?} from keyring: {:?}", account, res);
                return Err(crate::AppError::KeyringLoadError);
            }
        };

        // TODO: remove in favor of typestate
        let AccountConfig::Gmail {
            history_id: _,
            scopes,
        } = account.config;

        let s = Self {
            inner: Arc::new(Inner {
                token: Mutex::new(TokenInfo {
                    // empty since access_token is not persisted
                    access_token: String::new(),
                    refresh_token,
                    // always refresh the access token on first use
                    expires_on: SystemTime::UNIX_EPOCH,
                    scopes,
                }),
                profile: Profile {
                    email_address: Some(account.email),
                    // TODO: check if needed
                    history_id: None,
                    // TODO: check if needed
                    messages_total: None,

                    threads_total: None,
                },
                oauth_client: create_oauth2_client(None)?,
                http_client,
            }),
        };

        Ok(s)
    }
}

impl Inner {
    /// Ensures refreshed credentials
    async fn enshure_refresh(&self) -> Result<(), crate::AppError> {
        let mut token = self.token.lock().await;

        // if the expiry date is within than 60 seconds from now, refresh the token
        // get the elapsed time since expiry
        match SystemTime::now().duration_since(token.expires_on) {
            // expiry has passed, refresh token
            Ok(_) => self.refresh(&mut token).await,

            // errors if token.expires_on is in the future
            // this err contains the duration until expiry
            // if it's <= 60s, still refresh the token
            Err(err) if err.duration() <= Duration::from_secs(60) => self.refresh(&mut token).await,

            // expiry is not within 60s, do nothing
            _ => Ok(()),
        }
    }

    async fn refresh(&self, token: &mut TokenInfo) -> Result<(), crate::AppError> {
        info!("Refreshing Gmail authorization");

        let res = self
            .oauth_client
            .exchange_refresh_token(&token.refresh_token)
            .request_async(&self.http_client)
            .await
            .map_err(|error| match error {
                oauth2::RequestTokenError::Request(_) => crate::AppError::EmailNetworkError,
                _ => crate::AppError::EmailAuthorizationRequired,
            })?;

        if let Some(scopes) = res.scopes() {
            token.scopes = scopes.iter().map(|scope| scope.to_string()).collect();
        }
        let new_access_token = res.access_token().clone();

        token.access_token = new_access_token.into_secret();
        token.expires_on =
            SystemTime::now() + res.expires_in().unwrap_or(Duration::from_secs(3600));
        Ok(())
    }
}

type OAuthClient = BasicClient<
    EndpointSet,    // HasAuthUrl
    EndpointNotSet, // HasDeviceAuthUrl
    EndpointNotSet, // HasIntrospectionUrl
    EndpointNotSet, // HasRevocationUrl
    EndpointSet,    // HasTokenUrl
>;

/// **PKCE Flow with localhost redirect**
///
/// From [https://developers.google.com/identity/protocols/oauth2/native-app]
/// TODO:
/// - Errors from [https://developers.google.com/identity/protocols/oauth2/native-app#authorization-errors]
/// - implement Dpop [https://developers.google.com/identity/protocols/oauth2/native-app#constructing-dpop-proof]
async fn oauth2_flow(http_client: reqwest::Client) -> Result<TempAuth, crate::AppError> {
    // listen for the local redirect on an ephemeral port

    let tcp_listener = TcpListener::bind("127.0.0.1:0").await.map_err(|e| {
        error!("while binding tcp listener: {e:#?}");
        gmail::GmailError::OauthTcpListen
    })?;

    let local_addr = tcp_listener.local_addr().map_err(|e| {
        error!("while getting local addr: {e:#?}");
        gmail::GmailError::OauthTcpListen
    })?;

    let client = create_oauth2_client(Some(local_addr))?;

    // generate a PKCE Code challenge
    let (pkce_challenge, pkce_verifier) = PkceCodeChallenge::new_random_sha256();

    let requested_scope = Scope::new("https://www.googleapis.com/auth/gmail.modify".to_string());

    // Generate the full authorization URL.
    let (auth_url, csrf_token) = client
        .authorize_url(CsrfToken::new_random)
        // Set the desired scopes
        .add_scope(requested_scope)
        .set_pkce_challenge(pkce_challenge)
        .url();

    // Open the authorization URL in the user's browser.
    open::that(auth_url.as_str()).map_err(|e| {
        error!("while reading oauth2 redirect: {e:#?}");
        gmail::GmailError::OauthRedirect
    })?;

    // Wait for the user to complete the authorization process.
    let (stream, _) = tcp_listener.accept().await.map_err(|e| {
        error!("while waiting for oauth2 redirect stream connection: {e:#?}");
        gmail::GmailError::OauthRedirect
    })?;

    let mut reader = BufReader::new(stream);
    let mut buf = String::new();
    // Read the first line of the response
    reader.read_line(&mut buf).await.map_err(|e| {
        error!("while reading oauth2 redirect: {e:#?}");
        gmail::GmailError::OauthRedirect
    })?;

    // the line carries the authorization code, so it stays out of the log
    info!("got the oauth2 redirect");
    // respond with a 200 OK
    reader
        .into_inner() // respond with a small html page
        .write_all(b"HTTP/1.1 200 OK\nContent-Type: text/html\nContent-Length: 57\n\n<html><body><h1>You may return to aime</h1></body></html>")
        .await
        .map_err(|e| {
            error!("io error while responding to oauth2 redirect: {e:#?}");
            gmail::GmailError::OauthHttpResp
        })?;

    let code = parse_redirect(&buf, &csrf_token)?;

    let c = client
        .exchange_code(code)
        .set_pkce_verifier(pkce_verifier)
        .request_async(&http_client)
        .await
        .map_err(|_| crate::AppError::EmailAuthorizationRequired)?;

    let access_token = c.access_token().clone();
    let refresh_token = c
        .refresh_token()
        .ok_or(crate::AppError::EmailAuthorizationRequired)?
        .clone();
    let expires_on = SystemTime::now() + c.expires_in().unwrap_or(Duration::new(3600, 0));

    let scopes: Vec<String> = c
        .scopes()
        .ok_or(crate::AppError::EmailAuthorizationRequired)?
        .iter()
        .map(|it| it.to_string())
        .collect();
    if !has_mail_scope(&scopes) {
        return Err(crate::AppError::EmailAuthorizationRequired);
    }

    Ok(TempAuth {
        token: TokenInfo {
            access_token: access_token.into_secret(),
            refresh_token,
            expires_on,
            scopes,
            // todo: check if id_token gets returned by google
            // id_token: None,
        },
        client,
        http_client,
    })
}

/// reads the code out of the first line of the redirect,
/// "GET /?state=...&iss=...&code=...&scope=... HTTP/1.1"
fn parse_redirect(
    line: &str,
    csrf_token: &CsrfToken,
) -> Result<AuthorizationCode, crate::AppError> {
    let endpoint = line
        .split_whitespace()
        .nth(1)
        .ok_or(crate::AppError::OAuth)?;
    let url = Url::parse(&format!("http://localhost{endpoint}"))
        .map_err(|_| crate::AppError::OAuth)?;
    let query_params = url.query_pairs().collect::<HashMap<_, _>>();

    let state = query_params
        .get("state")
        .map(|s| CsrfToken::new(s.to_string()))
        .ok_or(crate::AppError::OAuth)?;
    // this uses feature `timing-resistant-secret-traits` to compare `state` with `csrf_token` in a timing-resistant way
    if &state != csrf_token {
        return Err(crate::AppError::OAuth);
    }

    query_params
        .get("code")
        .map(|c| AuthorizationCode::new(c.to_string()))
        // there is none if the user cancelled on the google page
        .ok_or(crate::AppError::EmailAuthorizationRequired)
}

// this is the OAuth2 client used for Gmail authentication
// TODO: this listens to the same http port every time. when we need to do reauth, maybe we should
// keep the TcpListener on the same addr => store it?
// since its ephemeral right now, we need a different solution eventually
fn create_oauth2_client(
    local_redirect_addr: Option<std::net::SocketAddr>,
) -> Result<OAuthClient, crate::AppError> {
    let client =
        oauth2::basic::BasicClient::new(ClientId::new(CLIENT_SECRET.client_id.to_string()))
            .set_auth_uri(
                AuthUrl::new(CLIENT_SECRET.auth_uri.to_string())
                    .map_err(|_| gmail::GmailError::AuthUrlParse)?,
            )
            .set_token_uri(
                TokenUrl::new(CLIENT_SECRET.token_uri.to_string())
                    .map_err(|_| gmail::GmailError::TokenUrlParse)?,
            )
            .set_client_secret(oauth2::ClientSecret::new(
                CLIENT_SECRET.client_secret.to_string(),
            ));
    // Set the URL the user will be redirected to after the authorization process.

    match local_redirect_addr {
        Some(addr) => {
            let client = client.set_redirect_uri(
                // TODO: add err variant
                RedirectUrl::new(format!("http://{addr}"))
                    .map_err(|_| gmail::GmailError::RedirectUrlParse)?,
            );
            Ok(client)
        }
        None => Ok(client),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mail_scope_and_debug_do_not_expose_credentials() {
        assert!(has_mail_scope(&[
            "https://www.googleapis.com/auth/gmail.modify".into()
        ]));
        assert!(has_mail_scope(&["https://mail.google.com/".into()]));
        assert!(!has_mail_scope(&[
            "https://www.googleapis.com/auth/gmail.readonly".into()
        ]));
        let token = TokenInfo {
            access_token: "private-access-value".into(),
            refresh_token: RefreshToken::new("private-refresh-value".into()),
            expires_on: SystemTime::UNIX_EPOCH,
            scopes: vec![],
        };
        let debug = format!("{token:?}");
        assert!(!debug.contains("private-access-value"));
        assert!(!debug.contains("private-refresh-value"));
    }

    #[test]
    fn redirect_needs_our_state_and_a_code() {
        let csrf = CsrfToken::new("ours".into());
        let parse = |line: &str| parse_redirect(line, &csrf);
        let ok = parse("GET /?state=ours&code=abc HTTP/1.1").unwrap();
        assert_eq!(ok.secret(), "abc");
        assert!(matches!(
            parse("GET /?state=ours&error=access_denied HTTP/1.1"),
            Err(crate::AppError::EmailAuthorizationRequired)
        ));
        for bad in [
            "",
            "GET",
            "GET /?code=abc HTTP/1.1",
            "GET /?state=theirs&code=abc HTTP/1.1",
            "GET :x HTTP/1.1",
        ] {
            assert!(matches!(parse(bad), Err(crate::AppError::OAuth)), "{bad}");
        }
    }
}
