//! Where models come from. The keys are in the keyring and never reach the webview or a log.

use std::time::Duration;

use oauth2::url::Host;
use reqwest::{Client, ClientBuilder};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager, State, Url};

use super::{
    chat::Effort,
    chatgpt::ChatGpt,
    litert::LiteRt,
    store::now,
    wire::{aime, anthropic, completions, ollama, responses, Out, Request},
    AiError,
};
use crate::{aime::client::AimeClient, email::drafts::model::random_id, secret_store, DbPool};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Type, sqlx::Type)]
pub enum ProviderKind {
    Anthropic,
    OpenAi,
    Google,
    /// the ChatGPT subscription of the user
    ChatGpt,
    /// credits of the aime account
    Aime,
    Ollama,
    LiteRt,
    /// any other server with the chat completions api of OpenAI
    Custom,
}

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct Provider {
    /// the kind for all but custom ones, those there can be many of
    pub id: String,
    pub kind: ProviderKind,
    pub name: String,
    pub base_url: Option<String>,
    /// a key or login is stored
    pub has_key: bool,
    /// mail does not leave this device
    pub local: bool,
}

/// What the settings send. A key is only ever written.
// no Debug: the key is a credential
#[derive(Deserialize, Type)]
pub struct NewProvider {
    /// `None` for a new custom one
    pub id: Option<String>,
    pub kind: ProviderKind,
    pub name: String,
    pub base_url: Option<String>,
    /// `None` keeps the stored one
    pub key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct Model {
    pub id: String,
    pub name: String,
    /// without tools a model can only talk
    pub tools: bool,
    /// empty if it cannot be chosen
    pub efforts: Vec<Effort>,
}

/// One stop of the model slider
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct ModelStop {
    pub provider: String,
    pub model: String,
    /// as shown, a model id is rarely nice to read
    pub name: String,
    pub effort: Option<Effort>,
    /// css color, `#rrggbb`
    pub color: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct AiSettings {
    pub stops: Vec<ModelStop>,
    /// index of the stop that new chats begin with
    pub start: u32,
}

/// Bigger ones are a mistake or an attack on the database
const MAX_STOPS: usize = 6;
const SETTINGS: &str = "ai_settings";

type Result<T> = std::result::Result<T, AiError>;

pub struct Providers {
    /// `None` in tests
    app: Option<AppHandle>,
    db: DbPool,
    http: Client,
    /// ignores the proxy of the system, what stays on this device must not take a detour
    local_http: Client,
    secrets: Secrets,
    pub chatgpt: ChatGpt,
    pub litert: LiteRt,
    aime_limits: aime::Limits,
}

/// Keys and logins by the id of the provider
#[derive(Clone)]
pub enum Secrets {
    Keyring(AppHandle),
    #[cfg(test)]
    Memory(std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, String>>>),
}

impl Secrets {
    pub fn get(&self, id: &str) -> Result<Option<String>> {
        match self {
            Self::Keyring(app) => Ok(secret_store::get_password(
                app,
                &secret_store::fmt_ai_provider_keyring_user(id),
            )?),
            #[cfg(test)]
            Self::Memory(all) => Ok(all.lock().unwrap().get(id).cloned()),
        }
    }

    pub fn set(&self, id: &str, secret: &str) -> Result<()> {
        match self {
            Self::Keyring(app) => {
                let key = secret_store::fmt_ai_provider_keyring_user(id);
                Ok(secret_store::set_password(app, &key, secret)?)
            }
            #[cfg(test)]
            Self::Memory(all) => {
                all.lock().unwrap().insert(id.into(), secret.into());
                Ok(())
            }
        }
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        match self {
            Self::Keyring(app) => Ok(secret_store::delete_password(
                app,
                &secret_store::fmt_ai_provider_keyring_user(id),
            )?),
            #[cfg(test)]
            Self::Memory(all) => {
                all.lock().unwrap().remove(id);
                Ok(())
            }
        }
    }
}

struct Row {
    id: String,
    kind: ProviderKind,
    name: String,
    base_url: Option<String>,
}

impl Row {
    /// Mail does not leave this device. Nobody knows where a custom server sends it.
    fn keeps_mail_here(&self) -> bool {
        match self.kind {
            ProviderKind::LiteRt => true,
            ProviderKind::Ollama => is_loopback(self.base_url.as_deref().unwrap_or(ollama::URL)),
            _ => false,
        }
    }
}

fn client() -> ClientBuilder {
    Client::builder()
        // a redirect would carry the key and the mail to wherever it points
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
}

impl Providers {
    pub fn new(app: Option<AppHandle>, db: DbPool) -> Self {
        let http = client().build().expect("Client should build");
        let secrets = match &app {
            Some(app) => Secrets::Keyring(app.clone()),
            #[cfg(test)]
            None => Secrets::Memory(Default::default()),
            #[cfg(not(test))]
            None => unreachable!("only tests have no app"),
        };
        Self {
            db,
            local_http: client().no_proxy().build().expect("Client should build"),
            chatgpt: ChatGpt::new(http.clone(), secrets.clone()),
            http,
            secrets,
            litert: LiteRt::default(),
            aime_limits: aime::Limits::default(),
            app,
        }
    }

    async fn rows(&self) -> Result<Vec<Row>> {
        Ok(sqlx::query_as!(
            Row,
            r#"SELECT id AS "id!", kind AS "kind: ProviderKind", name, base_url
             FROM ai_providers ORDER BY created_at, id"#
        )
        .fetch_all(&self.db)
        .await?)
    }

    async fn row(&self, id: &str) -> Result<Row> {
        let row = self.rows().await?.into_iter().find(|it| it.id == id);
        row.ok_or(AiError::NoProvider)
    }

    fn describe(&self, row: Row) -> Result<Provider> {
        let has_key = match row.kind {
            ProviderKind::ChatGpt => self.chatgpt.logged_in()?,
            ProviderKind::Aime | ProviderKind::Ollama | ProviderKind::LiteRt => false,
            _ => self.secrets.get(&row.id)?.is_some(),
        };
        Ok(Provider {
            has_key,
            local: row.keeps_mail_here(),
            id: row.id,
            kind: row.kind,
            name: row.name,
            base_url: row.base_url,
        })
    }

    pub async fn list(&self) -> Result<Vec<Provider>> {
        let rows = self.rows().await?;
        rows.into_iter().map(|row| self.describe(row)).collect()
    }

    pub async fn save(&self, new: NewProvider) -> Result<Provider> {
        let id = match (new.kind, new.id) {
            (ProviderKind::Custom, Some(id)) => self.row(&id).await?.id,
            (ProviderKind::Custom, None) => random_id(),
            (kind, _) => format!("{kind:?}"),
        };
        let base_url = match (new.kind, new.base_url.as_deref().map(str::trim)) {
            (ProviderKind::Custom, Some(url)) => Some(server_url(url)?),
            (ProviderKind::Custom, None) => return Err(AiError::InvalidUrl),
            (ProviderKind::Ollama, Some(url)) if !url.is_empty() => Some(server_url(url)?),
            _ => None,
        };
        let name = new.name.trim();
        let row = Row {
            name: match name {
                "" => base_url.clone().unwrap_or_else(|| id.clone()),
                name => name.chars().take(60).collect(),
            },
            id,
            kind: new.kind,
            base_url,
        };

        let key = new.key.as_deref().map(str::trim);
        // anything else cannot be sent as a header
        if key.is_some_and(|it| !it.bytes().all(|it| it.is_ascii_graphic())) {
            return Err(AiError::KeyRefused);
        }
        // the stored key was meant for the server it was entered for
        let old = self.rows().await?.into_iter().find(|it| it.id == row.id);
        if old.is_some_and(|old| {
            old.base_url.as_deref().map(origin) != row.base_url.as_deref().map(origin)
        }) {
            self.secrets.delete(&row.id)?;
        }
        self.write(&row).await?;
        // last, a key must never belong to an address it was not entered for
        match key {
            Some("") => self.secrets.delete(&row.id)?,
            Some(key) => self.secrets.set(&row.id, key)?,
            None => {}
        }
        self.describe(row)
    }

    async fn write(&self, row: &Row) -> Result<()> {
        let now = now();
        sqlx::query!(
            "INSERT INTO ai_providers (id, kind, name, base_url, created_at) VALUES (?, ?, ?, ?, ?)
             ON CONFLICT (id) DO UPDATE SET name = excluded.name, base_url = excluded.base_url",
            row.id,
            row.kind,
            row.name,
            row.base_url,
            now
        )
        .execute(&self.db)
        .await?;
        Ok(())
    }

    pub async fn delete(&self, id: &str) -> Result<()> {
        let row = self.row(id).await?;
        match row.kind {
            ProviderKind::ChatGpt => self.chatgpt.log_out().await?,
            ProviderKind::LiteRt => self.litert.stop(),
            _ => self.secrets.delete(id)?,
        }
        sqlx::query!("DELETE FROM ai_providers WHERE id = ?", id)
            .execute(&self.db)
            .await?;
        Ok(())
    }

    pub async fn chatgpt_log_in(&self) -> Result<Provider> {
        self.chatgpt.log_in().await?;
        let row = Row {
            id: format!("{:?}", ProviderKind::ChatGpt),
            kind: ProviderKind::ChatGpt,
            name: "ChatGPT".into(),
            base_url: None,
        };
        self.write(&row).await?;
        self.describe(row)
    }

    pub async fn settings(&self) -> Result<AiSettings> {
        let value = sqlx::query_scalar!("SELECT value FROM settings WHERE key = ?", SETTINGS)
            .fetch_optional(&self.db)
            .await?;
        Ok(match value {
            Some(value) => serde_json::from_str(&value)?,
            None => AiSettings::default(),
        })
    }

    pub async fn save_settings(&self, settings: &AiSettings) -> Result<()> {
        let mut settings = settings.clone();
        settings.stops.truncate(MAX_STOPS);
        settings.start = settings
            .start
            .min(settings.stops.len().saturating_sub(1) as u32);
        let value = serde_json::to_string(&settings)?;
        sqlx::query!(
            "INSERT INTO settings (key, value) VALUES (?, ?)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            SETTINGS,
            value
        )
        .execute(&self.db)
        .await?;
        Ok(())
    }

    fn key(&self, row: &Row) -> Result<String> {
        self.secrets.get(&row.id)?.ok_or(AiError::KeyMissing)
    }

    fn aime(&self) -> Result<State<'_, AimeClient>> {
        let app = self.app.as_ref().ok_or(AiError::NoProvider)?;
        Ok(app.state::<AimeClient>())
    }

    /// What is not encrypted stays at home, and must not take a detour through a proxy
    fn http(&self, row: &Row) -> &Client {
        let plain = |it: &String| it.starts_with("http://");
        match row.keeps_mail_here() || row.base_url.as_ref().is_some_and(plain) {
            true => &self.local_http,
            false => &self.http,
        }
    }

    pub async fn models(&self, id: &str) -> Result<Vec<Model>> {
        let row = self.row(id).await?;
        let http = self.http(&row);
        let asked = async {
            match row.kind {
                ProviderKind::Anthropic => {
                    anthropic::models(http, anthropic::URL, &self.key(&row)?).await
                }
                ProviderKind::OpenAi => {
                    responses::models(http, responses::URL, &self.key(&row)?, false).await
                }
                ProviderKind::ChatGpt => {
                    let token = self.chatgpt.token().await?;
                    responses::models(http, responses::URL, &token, true).await
                }
                ProviderKind::Google => {
                    let key = self.key(&row)?;
                    completions::models(http, row.kind, completions::GOOGLE_URL, Some(&key)).await
                }
                ProviderKind::Custom => {
                    let url = row.base_url.as_deref().ok_or(AiError::InvalidUrl)?;
                    let key = self.secrets.get(&row.id)?;
                    completions::models(http, row.kind, url, key.as_deref()).await
                }
                ProviderKind::Ollama => {
                    ollama::models(http, row.base_url.as_deref().unwrap_or(ollama::URL)).await
                }
                ProviderKind::LiteRt => self.litert.models(),
                ProviderKind::Aime => aime::models(&*self.aime()?, &self.aime_limits).await,
            }
        };
        tokio::time::timeout(Duration::from_secs(30), asked)
            .await
            .map_err(|_| AiError::Unreachable)?
    }

    /// Mail of the user leaves the device here, and nowhere else in a chat
    pub async fn chat(
        &self,
        provider: &str,
        request: &Request<'_>,
        out: &mut Out<'_>,
    ) -> Result<()> {
        let row = self.row(provider).await?;
        let http = self.http(&row);
        match row.kind {
            ProviderKind::Anthropic => {
                anthropic::chat(http, anthropic::URL, &self.key(&row)?, request, out).await
            }
            ProviderKind::OpenAi => {
                responses::chat(http, responses::URL, &self.key(&row)?, false, request, out).await
            }
            ProviderKind::ChatGpt => {
                let token = self.chatgpt.token().await?;
                responses::chat(http, responses::URL, &token, true, request, out).await
            }
            ProviderKind::Google => {
                let key = self.key(&row)?;
                completions::chat(http, completions::GOOGLE_URL, Some(&key), request, out).await
            }
            ProviderKind::Custom => {
                let url = row.base_url.as_deref().ok_or(AiError::InvalidUrl)?;
                let key = self.secrets.get(&row.id)?;
                completions::chat(http, url, key.as_deref(), request, out).await
            }
            ProviderKind::Ollama => {
                let url = row.base_url.as_deref().unwrap_or(ollama::URL);
                ollama::chat(http, url, request, out).await
            }
            ProviderKind::LiteRt => {
                let turn = self.litert.turn(http).await?;
                let stop = completions::chat(http, turn.url(), None, request, out).await;
                turn.done();
                stop
            }
            ProviderKind::Aime => aime::chat(&*self.aime()?, &self.aime_limits, request, out).await,
        }
    }

    pub async fn keeps_mail_here(&self, provider: &str) -> Result<bool> {
        Ok(self.row(provider).await?.keeps_mail_here())
    }

    /// Nobody knows how well a model that runs at home judges
    pub async fn is_small(&self, provider: &str) -> Result<bool> {
        let row = self.row(provider).await?;
        Ok(row.keeps_mail_here() || row.base_url.as_deref().is_some_and(is_loopback))
    }
}

/// What the user typed as the address of a server, without the slash at the end. Mail and key go there,
/// so it has to be encrypted unless it stays at home.
fn server_url(typed: &str) -> Result<String> {
    let url = Url::parse(typed).map_err(|_| AiError::InvalidUrl)?;
    let plain_is_fine = match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback() || ip.is_private(),
        Some(Host::Ipv6(ip)) => ip.is_loopback() || ip.is_unique_local(),
        Some(Host::Domain(name)) => name == "localhost" || name.ends_with(".local"),
        None => return Err(AiError::InvalidUrl),
    };
    let encrypted = url.scheme() == "https" || url.scheme() == "http" && plain_is_fine;
    let extra = !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some();
    if !encrypted || extra {
        return Err(AiError::InvalidUrl);
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

fn origin(url: &str) -> String {
    Url::parse(url)
        .map(|it| it.origin().ascii_serialization())
        .unwrap_or_default()
}

fn is_loopback(url: &str) -> bool {
    Url::parse(url).is_ok_and(|url| match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain(name)) => name == "localhost",
        None => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::tests::database;

    fn custom(id: Option<String>, url: &str, key: Option<&str>) -> NewProvider {
        NewProvider {
            id,
            kind: ProviderKind::Custom,
            name: "Mine".into(),
            base_url: Some(url.into()),
            key: key.map(Into::into),
        }
    }

    #[test]
    fn mail_only_goes_over_the_internet_encrypted() {
        for (typed, url) in [
            (
                "https://openrouter.ai/api/v1/",
                "https://openrouter.ai/api/v1",
            ),
            ("http://localhost:1234/v1", "http://localhost:1234/v1"),
            ("http://192.168.0.4:8000/v1", "http://192.168.0.4:8000/v1"),
        ] {
            assert_eq!(server_url(typed).as_deref(), Ok(url));
        }
        for typed in [
            "",
            "openrouter.ai/api/v1",
            "http://openrouter.ai/api/v1",
            "http://localhost.evil.com/v1",
            "ftp://localhost/",
            "file:///etc/passwd",
            "https://user:pass@example.com/v1",
            "https://example.com/v1?key=1",
        ] {
            assert_eq!(server_url(typed), Err(AiError::InvalidUrl), "{typed}");
        }
        assert!(is_loopback("http://127.0.0.1:11434") && is_loopback("http://[::1]:1"));
        assert!(!is_loopback("http://192.168.0.4") && !is_loopback("http://127.0.0.1.evil.com"));
    }

    #[tokio::test]
    async fn a_key_does_not_move_to_another_server() {
        let providers = Providers::new(None, database().await);
        let saved = providers
            .save(custom(None, "https://a.example/v1", Some(" key ")))
            .await
            .unwrap();
        assert!(saved.has_key && !saved.local);

        // another path or name is the same server
        let id = Some(saved.id.clone());
        let renamed = providers
            .save(custom(id.clone(), "https://a.example/v2", None))
            .await
            .unwrap();
        assert!(renamed.has_key);
        let moved = providers
            .save(custom(id, "https://b.example/v1", None))
            .await
            .unwrap();
        assert!(!moved.has_key);
        assert_eq!(providers.list().await.unwrap().len(), 1);

        providers.delete(&saved.id).await.unwrap();
        assert_eq!(providers.models(&saved.id).await, Err(AiError::NoProvider));
    }

    #[tokio::test]
    async fn settings_point_to_a_stop_that_exists() {
        let providers = Providers::new(None, database().await);
        assert_eq!(providers.settings().await.unwrap(), AiSettings::default());
        let stop = ModelStop {
            provider: "Ollama".into(),
            model: "m".into(),
            name: "M".into(),
            effort: None,
            color: "#000000".into(),
        };
        let settings = AiSettings {
            stops: vec![stop; 9],
            start: 8,
        };
        providers.save_settings(&settings).await.unwrap();
        let saved = providers.settings().await.unwrap();
        assert_eq!((saved.stops.len(), saved.start), (6, 5));
    }
}
