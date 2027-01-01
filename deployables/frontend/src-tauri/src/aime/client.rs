//! Login state of this device and the calls that need it
//!
//! The device key is the only secret on disk. A session token lives in memory and is opened with
//! the key when there is none yet or the server refuses the current one (expired or revoked).

use std::{
    future::Future,
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
};

use base64::{prelude::BASE64_STANDARD, Engine};
use log::{error, warn};
use reqwest::{
    header::{HeaderMap, HeaderValue},
    Method, Response, StatusCode,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use super::{
    api::{json, Api, ApiError},
    device_key::DeviceKey,
    AimeAccount, AimeAuth, AimeDevice, AimeError, AimeUsage, EnrollmentToken, LogOutResult,
    LoginMethod,
};
use crate::{
    backup::{NewBackup, OnProgress, ServerBackups},
    search::Embeddings,
    AppError,
};

mod passkey;

type Result<T> = std::result::Result<T, AimeError>;

/// Where one secret is kept between app starts, for example the enrolled device
pub trait SecretStore: Send + Sync {
    fn load(&self) -> std::result::Result<Option<String>, AppError>;
    fn save(&self, secret: &str) -> std::result::Result<(), AppError>;
    fn delete(&self) -> std::result::Result<(), AppError>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Device {
    id: i64,
    key: DeviceKey,
    /// unknown until the first account request when enrolled with a token
    email: Option<String>,
    /// unknown like the email, and for devices enrolled by an older version of the app
    #[serde(default)]
    account_id: Option<i64>,
}

#[derive(Default)]
struct State {
    /// false until the store was read once, so a failed read is tried again
    loaded: bool,
    device: Option<Arc<Device>>,
    session: Option<String>,
    /// of the login that ended last, what it left on this device is asked about afterwards
    last_account: Option<i64>,
}

pub struct AimeClient {
    api: Api,
    pub(super) browser: passkey::Browser,
    store: Box<dyn SecretStore>,
    /// called whenever the login state changes, also without the user doing anything
    on_change: Box<dyn Fn(AimeAuth) + Send + Sync>,
    state: Mutex<State>,
    /// held while logging in or renewing, so parallel calls share one new session
    auth_flow: tokio::sync::Mutex<()>,
}

impl AimeClient {
    pub fn new(
        base_url: &str,
        store: Box<dyn SecretStore>,
        on_change: Box<dyn Fn(AimeAuth) + Send + Sync>,
    ) -> Self {
        Self {
            api: Api::new(base_url),
            browser: passkey::Browser::default(),
            store,
            on_change,
            state: Mutex::default(),
            auth_flow: tokio::sync::Mutex::default(),
        }
    }

    /// Local knowledge only, does not talk to the server
    pub fn auth(&self) -> Result<AimeAuth> {
        Ok(match self.device()? {
            Some(device) => AimeAuth::LoggedIn {
                email: device.email.clone(),
            },
            None => AimeAuth::LoggedOut {
                device_removed: false,
            },
        })
    }

    pub async fn sign_up(&self, email: &str, password: &str) -> Result<()> {
        let body = json!({ "email": email, "password": password });
        self.api
            .call(Method::POST, "/v1/accounts", None, Some(&body))
            .await
            .map_err(|e| match e {
                ApiError::Status { code, .. } if code == StatusCode::CONFLICT => {
                    AimeError::EmailTaken
                }
                e => e.into(),
            })?;
        Ok(())
    }

    /// Every login method ends in an enrollment token, from there on they are all the same
    pub async fn log_in(&self, method: LoginMethod, device_name: &str) -> Result<AimeAuth> {
        // the user takes a while in the browser, so this is not under the lock
        let method = match method {
            LoginMethod::Passkey if self.device()?.is_none() => LoginMethod::EnrollmentToken {
                token: self.passkey_token().await?,
            },
            method => method,
        };
        {
            let _flow = self.auth_flow.lock().await;
            if self.device()?.is_some() {
                return Err(AimeError::AlreadyLoggedIn);
            }
            let (token, email) = match method {
                LoginMethod::Password { email, password } => {
                    let body = json!({ "email": email, "password": password });
                    let response = self
                        .api
                        .call(Method::POST, "/v1/auth/password", None, Some(&body))
                        .await?;
                    let enrollment: EnrollmentToken = json(response).await?;
                    (enrollment.enrollment_token, Some(email))
                }
                LoginMethod::EnrollmentToken { token } => (token, None),
                LoginMethod::Passkey => return Err(AimeError::AlreadyLoggedIn),
            };
            self.enroll(&token, email, device_name).await?;
        }

        // the device is enrolled now, whatever fails from here on is retried by the next call
        if let Err(e) = self.account().await {
            warn!("could not load the account after the login: {e}");
        }
        self.auth()
    }

    async fn enroll(&self, token: &str, email: Option<String>, name: &str) -> Result<()> {
        #[derive(Deserialize)]
        struct Created {
            device_id: i64,
        }

        let key = DeviceKey::generate();
        let body = json!({
            "enrollment_token": token.trim(),
            "name": name,
            "public_key": BASE64_STANDARD.encode(key.public_key()),
        });
        let response = self
            .api
            .call(Method::POST, "/v1/devices", None, Some(&body))
            .await
            .map_err(|e| match e {
                ApiError::Status { code, .. } if code == StatusCode::UNAUTHORIZED => {
                    AimeError::InvalidEnrollmentToken
                }
                e => e.into(),
            })?;
        let created: Created = json(response).await?;
        let device = Arc::new(Device {
            id: created.device_id,
            key,
            email,
            account_id: None,
        });

        if let Err(e) = self.save_device(&device) {
            // the key is lost after this, so do not leave its device on the account
            let _ = self.unenroll(&device).await;
            return Err(e);
        }
        let mut state = self.state();
        state.device = Some(device);
        state.session = None;
        drop(state);
        self.report_change();
        Ok(())
    }

    /// Forgets the device key and removes the device from the account. Works offline too, then the
    /// device stays on the account until it is removed from another one.
    pub async fn log_out(&self) -> Result<LogOutResult> {
        let device = self.device()?.ok_or(AimeError::LoggedOut)?;
        let forgotten = self.forget_device(false);
        let device_removed = match self.unenroll(&device).await {
            Ok(()) | Err(AimeError::UnknownDevice) => true,
            Err(e) => {
                warn!("could not remove this device from the account: {e}");
                false
            }
        };
        forgotten?;
        Ok(LogOutResult { device_removed })
    }

    /// Removes a device with nothing but its own key, the login state is not involved
    async fn unenroll(&self, device: &Device) -> Result<()> {
        let session = self.open_session(device).await?;
        let path = format!("/v1/devices/{}", device.id);
        self.api
            .call(Method::DELETE, &path, Some(&session), None)
            .await?;
        Ok(())
    }

    /// Ending the sessions alone would not last, every device opens a new one with its key. So
    /// this removes the devices, this one last to be able to retry when something fails.
    pub async fn log_out_everywhere(&self) -> Result<LogOutResult> {
        for device in self.devices().await?.iter().filter(|it| !it.current) {
            match self.delete_device(device.id).await {
                Ok(()) | Err(AimeError::UnknownDevice) => {}
                Err(e) => return Err(e),
            }
        }
        self.log_out().await
    }

    pub async fn account(&self) -> Result<AimeAccount> {
        let device = self.device()?.ok_or(AimeError::LoggedOut)?;
        let response = self.authed(Method::GET, "/v1/account", None).await?;
        let account: AimeAccount = json(response).await?;
        if device.email.as_ref() != Some(&account.email)
            || device.account_id != Some(account.account_id)
        {
            self.update_account(&device, &account)?;
        }
        Ok(account)
    }

    /// The account that is logged in, or was logged in last while the app ran. Only asks the server
    /// if this device never learned it.
    pub async fn account_id(&self) -> Result<Option<i64>> {
        match self.device()? {
            Some(device) => match device.account_id {
                Some(id) => Ok(Some(id)),
                None => Ok(Some(self.account().await?.account_id)),
            },
            None => Ok(self.state().last_account),
        }
    }

    pub async fn usage(&self, days: u32) -> Result<AimeUsage> {
        let path = format!("/v1/account/usage?days={days}");
        Ok(json(self.authed(Method::GET, &path, None).await?).await?)
    }

    pub async fn devices(&self) -> Result<Vec<AimeDevice>> {
        #[derive(Deserialize)]
        struct Devices {
            devices: Vec<AimeDevice>,
        }

        let response = self.authed(Method::GET, "/v1/devices", None).await?;
        Ok(json::<Devices>(response).await?.devices)
    }

    pub async fn rename_device(&self, id: i64, name: &str) -> Result<()> {
        let path = format!("/v1/devices/{id}");
        self.authed(Method::PATCH, &path, Some(json!({ "name": name })))
            .await?;
        Ok(())
    }

    pub async fn remove_device(&self, id: i64) -> Result<()> {
        if self.device()?.is_some_and(|own| own.id == id) {
            return self.log_out().await.map(|_| ());
        }
        self.delete_device(id).await
    }

    async fn delete_device(&self, id: i64) -> Result<()> {
        let path = format!("/v1/devices/{id}");
        self.authed(Method::DELETE, &path, None).await?;
        Ok(())
    }

    /// A one time token that enrolls another device
    pub async fn create_enrollment_token(&self, password: &str) -> Result<EnrollmentToken> {
        let body = json!({ "password": password });
        let response = self
            .authed(Method::POST, "/v1/enrollment-tokens", Some(body))
            .await?;
        Ok(json(response).await?)
    }

    pub async fn change_password(&self, current: &str, new: &str) -> Result<()> {
        let body = json!({ "current_password": current, "new_password": new });
        self.authed(Method::POST, "/v1/account/password", Some(body))
            .await?;
        Ok(())
    }

    pub async fn delete_account(&self, password: &str) -> Result<()> {
        // what this account leaves on the device is asked about after it is gone
        self.account_id().await?;
        let body = json!({ "password": password });
        self.authed(Method::DELETE, "/v1/account", Some(body))
            .await?;
        self.forget_device(false)
    }

    /// One vector per text. The server takes up to 64 texts with 8192 characters each.
    pub async fn embed(&self, texts: &[String]) -> Result<Embeddings> {
        let body = json!({ "texts": texts });
        let response = self.authed(Method::POST, "/v1/embed", Some(body)).await?;
        let embeddings: Embeddings = json(response).await?;
        let dim = embeddings.dim as usize;
        // a dim of 0 is how the index marks mail without text
        if dim == 0
            || embeddings.vectors.len() != texts.len()
            || embeddings.vectors.iter().any(|it| it.len() != dim)
        {
            return Err(AimeError::BadResponse);
        }
        Ok(embeddings)
    }

    /// What `GET /v1/models` answers
    pub async fn chat_models<T: DeserializeOwned>(&self) -> Result<T> {
        Ok(json(self.authed(Method::GET, "/v1/models", None).await?).await?)
    }

    /// The events of an answer as they come
    pub async fn chat(&self, body: &Value) -> Result<Response> {
        let api = &self.api;
        self.with_session(|session| async move { api.stream("/v1/chat", &session, body).await })
            .await
    }

    pub async fn backups(&self) -> Result<ServerBackups> {
        Ok(json(self.authed(Method::GET, "/v1/backups", None).await?).await?)
    }

    pub async fn upload_backup(&self, backup: &NewBackup, progress: OnProgress<'_>) -> Result<()> {
        let mut headers = HeaderMap::new();
        for (name, value) in [
            ("x-backup-version", &backup.version.to_string()),
            ("x-backup-meta", &backup.meta),
            ("x-backup-checksum", &backup.checksum),
        ] {
            let value = HeaderValue::from_str(value).map_err(|_| AimeError::BadResponse)?;
            headers.insert(name, value);
        }
        let api = &self.api;
        self.with_session(|session| {
            let headers = headers.clone();
            async move {
                api.upload("/v1/backups", &session, headers, &backup.file, progress)
                    .await
            }
        })
        .await?;
        Ok(())
    }

    pub async fn download_backup(
        &self,
        id: i64,
        to: &Path,
        progress: OnProgress<'_>,
    ) -> Result<()> {
        let (api, path) = (&self.api, &format!("/v1/backups/{id}"));
        self.with_session(|session| async move { api.download(path, &session, to, progress).await })
            .await
    }

    /// Also fine if it is gone already
    pub async fn delete_backup(&self, id: i64) -> Result<()> {
        let path = format!("/v1/backups/{id}");
        match self.authed(Method::DELETE, &path, None).await {
            Ok(_) | Err(AimeError::BackupGone) => Ok(()),
            Err(e) => Err(e),
        }
    }

    async fn authed(&self, method: Method, path: &str, body: Option<Value>) -> Result<Response> {
        let (api, method, body) = (&self.api, &method, body.as_ref());
        self.with_session(|session| async move {
            api.call(method.clone(), path, Some(&session), body).await
        })
        .await
    }

    /// Runs a request with the current session and once more with a new one if the server refuses
    /// it. That is safe for every route: the session is checked before anything else happens.
    async fn with_session<T, F>(&self, request: impl Fn(String) -> F) -> Result<T>
    where
        F: Future<Output = std::result::Result<T, ApiError>>,
    {
        let device = self.device()?.ok_or(AimeError::LoggedOut)?;
        let current = self.state().session.clone();
        let session = match current {
            Some(session) => session,
            None => self.renew_session(device.id, None).await?,
        };

        let result = request(session.clone()).await;
        if !matches!(result, Err(ApiError::SessionRejected)) {
            return Ok(result?);
        }

        let session = self.renew_session(device.id, Some(&session)).await?;
        Ok(request(session).await?)
    }

    /// `rejected` is the token the server refused, a parallel call may have replaced it already
    async fn renew_session(&self, device_id: i64, rejected: Option<&str>) -> Result<String> {
        let _flow = self.auth_flow.lock().await;
        // logged out, or logged in to something else, while waiting
        let device = self
            .device()?
            .filter(|it| it.id == device_id)
            .ok_or(AimeError::LoggedOut)?;

        if let Some(session) = self.state().session.clone() {
            if Some(session.as_str()) != rejected {
                return Ok(session);
            }
        }

        match self.open_session(&device).await {
            Ok(session) => {
                self.state().session = Some(session.clone());
                Ok(session)
            }
            Err(AimeError::UnknownDevice) => {
                warn!("this device was removed from the account");
                self.forget_device(true)?;
                Err(AimeError::LoggedOut)
            }
            Err(e) => Err(e),
        }
    }

    /// Challenge and response with the device key. The routes really are spelled "challange".
    async fn open_session(&self, device: &Device) -> Result<String> {
        #[derive(Deserialize)]
        struct Challenge {
            challange_id: i64,
            nonce: String,
        }
        #[derive(Deserialize)]
        struct Session {
            token: String,
        }

        let body = json!({ "device_id": device.id });
        let response = self
            .api
            .call(Method::POST, "/v1/auth/challange", None, Some(&body))
            .await?;
        let challenge: Challenge = json(response).await?;
        let nonce = BASE64_STANDARD
            .decode(&challenge.nonce)
            .map_err(|_| AimeError::BadResponse)?;

        let body = json!({
            "challange_id": challenge.challange_id,
            "nonce": challenge.nonce,
            "signature": BASE64_STANDARD.encode(device.key.sign_challenge(&nonce)),
        });
        let response = self
            .api
            .call(Method::POST, "/v1/auth/verify", None, Some(&body))
            .await
            .map_err(|e| match e {
                // the id belongs to another key, for example after the server database was reset
                // by the message too, a 401 from a proxy must not cost the key
                ApiError::Status {
                    code, ref message, ..
                } if code == StatusCode::UNAUTHORIZED && message == "unauthorized" => {
                    AimeError::UnknownDevice
                }
                e => e.into(),
            })?;
        Ok(json::<Session>(response).await?.token)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Read on first use and not at startup: some keychains ask the user first
    fn device(&self) -> Result<Option<Arc<Device>>> {
        let mut state = self.state();
        if !state.loaded {
            let stored = self
                .store
                .load()
                .map_err(|_| AimeError::Keyring)?
                .map(Zeroizing::new);
            state.device = stored.and_then(|json| match serde_json::from_str(&json) {
                Ok(device) => Some(Arc::new(device)),
                Err(_) => {
                    error!("the stored aime device is not readable, a new login is needed");
                    None
                }
            });
            state.loaded = true;
        }
        Ok(state.device.clone())
    }

    fn save_device(&self, device: &Device) -> Result<()> {
        let json = Zeroizing::new(serde_json::to_string(device).map_err(|_| AimeError::Keyring)?);
        self.store.save(&json).map_err(|_| AimeError::Keyring)
    }

    fn update_account(&self, device: &Arc<Device>, account: &AimeAccount) -> Result<()> {
        {
            let mut state = self.state();
            if !state.device.as_ref().is_some_and(|it| it.id == device.id) {
                return Ok(()); // logged out in the meantime
            }
            let updated = Device {
                email: Some(account.email.clone()),
                account_id: Some(account.account_id),
                ..Device::clone(device)
            };
            self.save_device(&updated)?;
            state.device = Some(Arc::new(updated));
        }
        self.report_change();
        Ok(())
    }

    /// `device_removed`: the server did it, not the user of this device
    fn forget_device(&self, device_removed: bool) -> Result<()> {
        let deleted = {
            let mut state = self.state();
            state.session = None;
            let Some(device) = state.device.take() else {
                return Ok(());
            };
            state.last_account = device.account_id;
            // under the lock, so it can never hit the key of a login that follows
            self.store.delete()
        };
        (self.on_change)(AimeAuth::LoggedOut { device_removed });
        deleted.map_err(|_| AimeError::Keyring)
    }

    fn report_change(&self) {
        if let Ok(auth) = self.auth() {
            (self.on_change)(auth);
        }
    }
}
