//! The client against a fake server that keeps the rules of deployables/backend/internal/httpapi

use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        atomic::{AtomicU32, Ordering::SeqCst},
        Arc, Mutex,
    },
};

use axum::{
    body::{Body, Bytes},
    extract::{Path, Request, State},
    http::{header, HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use base64::{prelude::BASE64_STANDARD, Engine};
use ml_dsa::{EncodedVerifyingKey, MlDsa65, Signature, VerifyingKey};
use oauth2::{PkceCodeChallenge, PkceCodeVerifier};
use serde_json::{json, Value};

use super::{
    client::{AimeClient, SecretStore},
    device_key::{DeviceKey, CHALLENGE_CONTEXT},
    AimeAuth, AimeError, LoginMethod,
};
use crate::{
    backup::{tests::TestDir, NewBackup},
    AppError,
};

const EMAIL: &str = "test@example.com";
pub const PASSWORD: &str = "correct horse battery staple";

#[derive(Clone, Default)]
struct MemoryStore {
    device: Arc<Mutex<Option<String>>>,
    broken: bool,
}

impl SecretStore for MemoryStore {
    fn load(&self) -> Result<Option<String>, AppError> {
        Ok(self.device.lock().unwrap().clone())
    }
    fn save(&self, device: &str) -> Result<(), AppError> {
        if self.broken {
            return Err(AppError::KeyringSaveError);
        }
        *self.device.lock().unwrap() = Some(device.to_owned());
        Ok(())
    }
    fn delete(&self) -> Result<(), AppError> {
        *self.device.lock().unwrap() = None;
        Ok(())
    }
}

#[derive(Default)]
struct Backend {
    password: Option<String>,
    enrollment_tokens: Vec<String>,
    /// name and public key
    devices: HashMap<i64, (String, Vec<u8>)>,
    challenges: HashMap<i64, (i64, String)>,
    /// token to device
    sessions: HashMap<String, i64>,
    next_id: i64,
    opened_sessions: u32,
    /// refuses the next signature with this message
    refuse_verify: Option<&'static str>,
    /// what the app sent with the last begin of a passkey
    passkey_begin: Value,
    /// instead of the page of the server
    passkey_link: Option<&'static str>,
    passkeys: BTreeMap<i64, String>,
    passkeys_off: bool,
    /// answers the next request with this instead
    fail_next: Option<(StatusCode, Option<&'static str>)>,
    /// headers and body
    backups: Vec<(HeaderMap, Bytes)>,
    /// answers every upload with this instead
    refuse_uploads: Option<(StatusCode, &'static str)>,
}

type Shared = Arc<Mutex<Backend>>;

impl Backend {
    fn id(&mut self) -> i64 {
        self.next_id += 1;
        self.next_id
    }

    fn enrollment_token(&mut self) -> String {
        let token = format!("enroll-{}", self.id());
        self.enrollment_tokens.push(token.clone());
        token
    }

    fn session_device(&self, headers: &HeaderMap) -> Result<i64, Response> {
        headers
            .get(header::AUTHORIZATION)
            .and_then(|it| it.to_str().ok()?.strip_prefix("Bearer "))
            .and_then(|token| self.sessions.get(token).copied())
            .ok_or_else(|| {
                let auth = [(header::WWW_AUTHENTICATE, r#"Bearer realm="aime""#)];
                (auth, error(StatusCode::UNAUTHORIZED, "unauthorized")).into_response()
            })
    }

    fn begin_passkey(&mut self, begin: Value) -> Response {
        self.passkey_begin = begin;
        let link = self.passkey_link.unwrap_or(PASSKEY_PAGE);
        let body = json!({ "url": link, "expires_at": "2030-01-01T00:00:00Z" });
        (StatusCode::CREATED, Json(body)).into_response()
    }

    /// the code only counts together with the verifier of the app that started, and once
    fn redeem_passkey(&mut self, req: &Value) -> bool {
        let verifier = PkceCodeVerifier::new(req["code_verifier"].as_str().unwrap().to_owned());
        let challenge = PkceCodeChallenge::from_code_verifier_sha256(&verifier);
        self.passkey_begin.take()["code_challenge"] == challenge.as_str() && req["code"] == "right"
    }

    fn check_password(&self, password: &Value) -> Result<(), Response> {
        match self.password.as_deref() == password.as_str() && self.password.is_some() {
            true => Ok(()),
            false => Err(error(StatusCode::UNAUTHORIZED, "invalid password")),
        }
    }
}

const PASSKEY_PAGE: &str = "https://aime.example.com/v1/passkey#ticket";

fn error(code: StatusCode, message: &str) -> Response {
    (code, Json(json!({ "error": message }))).into_response()
}

async fn fail_next(State(backend): State<Shared>, request: Request, next: Next) -> Response {
    let failure = backend.lock().unwrap().fail_next.take();
    let Some((code, retry_after)) = failure else {
        return next.run(request).await;
    };
    let mut response = error(code, "too many requests");
    if let Some(secs) = retry_after {
        let headers = response.headers_mut();
        headers.insert(header::RETRY_AFTER, secs.parse().unwrap());
    }
    response
}

fn router(backend: Shared) -> Router {
    type Answer = Result<Response, Response>;

    Router::new()
        .route(
            "/v1/accounts",
            post(async |State(b): State<Shared>, Json(req): Json<Value>| {
                let mut b = b.lock().unwrap();
                if b.password.is_some() {
                    return error(StatusCode::CONFLICT, "email already registred");
                }
                if req["password"].as_str().unwrap().len() < 12 {
                    return error(StatusCode::BAD_REQUEST, "password too short");
                }
                b.password = Some(req["password"].as_str().unwrap().to_owned());
                (StatusCode::CREATED, Json(json!({ "account_id": 1 }))).into_response()
            }),
        )
        .route(
            "/v1/auth/password",
            post(
                async |State(b): State<Shared>, Json(req): Json<Value>| -> Answer {
                    let mut b = b.lock().unwrap();
                    b.check_password(&req["password"])?;
                    let token = b.enrollment_token();
                    let body =
                        json!({ "enrollment_token": token, "expires_at": "2030-01-01T00:00:00Z" });
                    Ok(Json(body).into_response())
                },
            ),
        )
        .route(
            "/v1/enrollment-tokens",
            post(
                async |State(b): State<Shared>,
                       headers: HeaderMap,
                       Json(req): Json<Value>|
                       -> Answer {
                    let mut b = b.lock().unwrap();
                    b.session_device(&headers)?;
                    b.check_password(&req["password"])?;
                    let token = b.enrollment_token();
                    let body =
                        json!({ "enrollment_token": token, "expires_at": "2030-01-01T00:00:00Z" });
                    Ok((StatusCode::CREATED, Json(body)).into_response())
                },
            ),
        )
        .route(
            "/v1/devices",
            post(async |State(b): State<Shared>, Json(req): Json<Value>| {
                let mut b = b.lock().unwrap();
                let token = req["enrollment_token"].as_str().unwrap();
                let Some(i) = b.enrollment_tokens.iter().position(|it| it == token) else {
                    return error(StatusCode::UNAUTHORIZED, "invalid enrollment token");
                };
                b.enrollment_tokens.remove(i);
                let public_key = BASE64_STANDARD
                    .decode(req["public_key"].as_str().unwrap())
                    .unwrap();
                assert_eq!(public_key.len(), 1952);
                let id = b.id();
                let name = req["name"].as_str().unwrap().to_owned();
                b.devices.insert(id, (name, public_key));
                (StatusCode::CREATED, Json(json!({ "device_id": id }))).into_response()
            })
            .get(
                async |State(b): State<Shared>, headers: HeaderMap| -> Answer {
                    let b = b.lock().unwrap();
                    let current = b.session_device(&headers)?;
                    let devices: Vec<Value> = b
                        .devices
                        .iter()
                        .map(|(id, (name, _))| {
                            json!({ "id": id, "name": name, "pq_alg": "ml-dsa-65",
                            "created_at": "2026-01-01T00:00:00Z", "current": *id == current })
                        })
                        .collect();
                    Ok(Json(json!({ "devices": devices })).into_response())
                },
            ),
        )
        .route(
            "/v1/devices/{id}",
            delete(
                async |State(b): State<Shared>,
                       headers: HeaderMap,
                       Path(id): Path<i64>|
                       -> Answer {
                    let mut b = b.lock().unwrap();
                    b.session_device(&headers)?;
                    if b.devices.remove(&id).is_none() {
                        return Err(error(StatusCode::NOT_FOUND, "unknown device"));
                    }
                    b.sessions.retain(|_, device| *device != id);
                    Ok(StatusCode::NO_CONTENT.into_response())
                },
            )
            .patch(
                async |State(b): State<Shared>,
                       headers: HeaderMap,
                       Path(id): Path<i64>,
                       Json(req): Json<Value>|
                       -> Answer {
                    let mut b = b.lock().unwrap();
                    b.session_device(&headers)?;
                    let device = b
                        .devices
                        .get_mut(&id)
                        .ok_or_else(|| error(StatusCode::NOT_FOUND, "unknown device"))?;
                    device.0 = req["name"].as_str().unwrap().to_owned();
                    Ok(StatusCode::NO_CONTENT.into_response())
                },
            ),
        )
        .route(
            "/v1/auth/challange",
            post(async |State(b): State<Shared>, Json(req): Json<Value>| {
                let mut b = b.lock().unwrap();
                let device = req["device_id"].as_i64().unwrap();
                if !b.devices.contains_key(&device) {
                    return error(StatusCode::NOT_FOUND, "unknown device");
                }
                let id = b.id();
                let nonce = BASE64_STANDARD.encode([id as u8; 32]);
                b.challenges.insert(id, (device, nonce.clone()));
                let body = json!({ "challange_id": id, "nonce": nonce });
                (StatusCode::CREATED, Json(body)).into_response()
            }),
        )
        .route(
            "/v1/auth/verify",
            post(async |State(b): State<Shared>, Json(req): Json<Value>| {
                let mut b = b.lock().unwrap();
                let challenge = b.challenges.remove(&req["challange_id"].as_i64().unwrap());
                let Some((device, nonce)) = challenge.filter(|it| req["nonce"] == it.1) else {
                    return error(StatusCode::BAD_REQUEST, "invalid challange");
                };
                if !verify(
                    &b.devices[&device].1,
                    &nonce,
                    req["signature"].as_str().unwrap(),
                ) {
                    return error(StatusCode::UNAUTHORIZED, "unauthorized");
                }
                if let Some(message) = b.refuse_verify.take() {
                    return error(StatusCode::UNAUTHORIZED, message);
                }
                let token = format!("session-{}", b.id());
                b.sessions.insert(token.clone(), device);
                b.opened_sessions += 1;
                Json(json!({ "token": token, "expires_at": "2030-01-01T00:00:00Z" }))
                    .into_response()
            }),
        )
        .route(
            "/v1/account",
            get(
                async |State(b): State<Shared>, headers: HeaderMap| -> Answer {
                    b.lock().unwrap().session_device(&headers)?;
                    let body = json!({ "account_id": 1, "email": EMAIL,
                    "balance_microcredits": -5, "created_at": "2026-01-01T00:00:00Z" });
                    Ok(Json(body).into_response())
                },
            )
            .delete(
                async |State(b): State<Shared>,
                       headers: HeaderMap,
                       Json(req): Json<Value>|
                       -> Answer {
                    let mut b = b.lock().unwrap();
                    b.session_device(&headers)?;
                    b.check_password(&req["password"])?;
                    *b = Backend::default();
                    Ok(StatusCode::NO_CONTENT.into_response())
                },
            ),
        )
        .route(
            "/v1/account/password",
            post(
                async |State(b): State<Shared>,
                       headers: HeaderMap,
                       Json(req): Json<Value>|
                       -> Answer {
                    let mut b = b.lock().unwrap();
                    b.session_device(&headers)?;
                    b.check_password(&req["current_password"])?;
                    b.password = Some(req["new_password"].as_str().unwrap().to_owned());
                    Ok(StatusCode::NO_CONTENT.into_response())
                },
            ),
        )
        .route(
            "/v1/embed",
            post(
                async |State(b): State<Shared>, headers: HeaderMap, Json(req): Json<Value>| -> Answer {
                    b.lock().unwrap().session_device(&headers)?;
                    let texts = req["texts"].as_array().unwrap();
                    // forgets one when asked for too many
                    let vectors: Vec<_> = texts.iter().take(2).map(|_| [0.6, 0.8]).collect();
                    let usage = json!({ "input_tokens": 1, "cost_microcredits": 20, "balance_microcredits": 5 });
                    Ok(Json(json!({ "model": "bge", "dim": 2, "vectors": vectors, "usage": usage }))
                        .into_response())
                },
            ),
        )
        .route(
            "/v1/backups",
            post(
                async |State(b): State<Shared>, headers: HeaderMap, body: Bytes| -> Answer {
                    let mut b = b.lock().unwrap();
                    b.session_device(&headers)?;
                    if let Some((code, message)) = b.refuse_uploads {
                        return Err(error(code, message));
                    }
                    b.backups.push((headers, body));
                    Ok(StatusCode::CREATED.into_response())
                },
            )
            .get(
                async |State(b): State<Shared>, headers: HeaderMap| -> Answer {
                    let b = b.lock().unwrap();
                    b.session_device(&headers)?;
                    let backups: Vec<Value> = b
                        .backups
                        .iter()
                        .enumerate()
                        .map(|(id, (headers, body))| {
                            let meta = headers["x-backup-meta"].as_bytes();
                            json!({ "id": id, "version": id + 1, "kind": "full",
                                "size_bytes": body.len(), "checksum": "",
                                "meta": serde_json::from_slice::<Value>(meta).unwrap(),
                                "created_at": "2026-01-02T03:04:05.678901Z" })
                        })
                        .collect();
                    let body = json!({ "next_version": backups.len() + 1,
                        "storage_used_bytes": 5, "backups": backups });
                    Ok(Json(body).into_response())
                },
            ),
        )
        .route(
            "/v1/backups/{id}",
            get(
                async |State(b): State<Shared>,
                       headers: HeaderMap,
                       Path(id): Path<usize>|
                       -> Answer {
                    let b = b.lock().unwrap();
                    b.session_device(&headers)?;
                    let backup = b.backups.get(id);
                    let (headers, body) =
                        backup.ok_or_else(|| error(StatusCode::NOT_FOUND, "unknown backup"))?;
                    if headers["x-backup-meta"] != r#"{"cut":true}"# {
                        return Ok(body.clone().into_response());
                    }
                    let half = body.slice(..body.len() / 2);
                    let parts = [Ok(half), Err(std::io::Error::other("connection lost"))];
                    let length = [(header::CONTENT_LENGTH, body.len())];
                    let parts = Body::from_stream(futures::stream::iter(parts));
                    Ok((length, parts).into_response())
                },
            )
            .delete(async |State(b): State<Shared>, headers: HeaderMap| -> Answer {
                b.lock().unwrap().session_device(&headers)?;
                Err(error(StatusCode::NOT_FOUND, "unknown backup"))
            }),
        )
        .merge(passkey_router())
        .layer(middleware::from_fn_with_state(backend.clone(), fail_next))
        .with_state(backend)
}

fn passkey_router() -> Router<Shared> {
    type Answer = Result<Response, Response>;

    Router::new()
        .route(
            "/v1/passkey",
            get(
                async |State(b): State<Shared>| match b.lock().unwrap().passkeys_off {
                    true => error(StatusCode::NOT_FOUND, "passkeys are off"),
                    false => "<!doctype html>".into_response(),
                },
            ),
        )
        .route(
            "/v1/auth/passkey/begin",
            post(async |State(b): State<Shared>, Json(req): Json<Value>| {
                b.lock().unwrap().begin_passkey(req)
            }),
        )
        .route(
            "/v1/auth/passkey/redeem",
            post(async |State(b): State<Shared>, Json(req): Json<Value>| {
                let mut b = b.lock().unwrap();
                if !b.redeem_passkey(&req) {
                    return error(StatusCode::UNAUTHORIZED, "passkey not accepted");
                }
                let token = b.enrollment_token();
                Json(json!({ "enrollment_token": token, "expires_at": "2030-01-01T00:00:00Z" }))
                    .into_response()
            }),
        )
        .route(
            "/v1/passkeys/begin",
            post(
                async |State(b): State<Shared>,
                       headers: HeaderMap,
                       Json(req): Json<Value>|
                       -> Answer {
                    let mut b = b.lock().unwrap();
                    b.session_device(&headers)?;
                    b.check_password(&req["password"])?;
                    Ok(b.begin_passkey(req))
                },
            ),
        )
        .route(
            "/v1/passkeys",
            post(
                async |State(b): State<Shared>,
                       headers: HeaderMap,
                       Json(req): Json<Value>|
                       -> Answer {
                    let mut b = b.lock().unwrap();
                    b.session_device(&headers)?;
                    if !b.redeem_passkey(&req) {
                        return Err(error(StatusCode::BAD_REQUEST, "passkey not accepted"));
                    }
                    let id = b.id();
                    let name = req["name"].as_str().unwrap().to_owned();
                    b.passkeys.insert(id, name);
                    Ok((StatusCode::CREATED, Json(json!({ "id": id }))).into_response())
                },
            )
            .get(
                async |State(b): State<Shared>, headers: HeaderMap| -> Answer {
                    let b = b.lock().unwrap();
                    b.session_device(&headers)?;
                    let passkeys: Vec<Value> = b
                        .passkeys
                        .iter()
                        .map(|(id, name)| {
                            json!({ "id": id, "name": name, "created_at": "2026-01-01T00:00:00Z" })
                        })
                        .collect();
                    Ok(Json(json!({ "passkeys": passkeys })).into_response())
                },
            ),
        )
        .route(
            "/v1/passkeys/{id}",
            delete(
                async |State(b): State<Shared>,
                       headers: HeaderMap,
                       Path(id): Path<i64>,
                       Json(req): Json<Value>|
                       -> Answer {
                    let mut b = b.lock().unwrap();
                    b.session_device(&headers)?;
                    b.check_password(&req["password"])?;
                    b.passkeys.remove(&id).unwrap();
                    Ok(StatusCode::NO_CONTENT.into_response())
                },
            )
            .patch(
                async |State(b): State<Shared>,
                       headers: HeaderMap,
                       Path(id): Path<i64>,
                       Json(req): Json<Value>|
                       -> Answer {
                    let mut b = b.lock().unwrap();
                    b.session_device(&headers)?;
                    let name = req["name"].as_str().unwrap().to_owned();
                    *b.passkeys.get_mut(&id).unwrap() = name;
                    Ok(StatusCode::NO_CONTENT.into_response())
                },
            ),
        )
}

fn verify(public_key: &[u8], nonce: &str, signature: &str) -> bool {
    let key = EncodedVerifyingKey::<MlDsa65>::try_from(public_key).unwrap();
    let signature = BASE64_STANDARD.decode(signature).unwrap();
    VerifyingKey::<MlDsa65>::decode(&key).verify_with_context(
        &BASE64_STANDARD.decode(nonce).unwrap(),
        CHALLENGE_CONTEXT,
        &Signature::try_from(signature.as_slice()).unwrap(),
    )
}

struct Server {
    url: String,
    backend: Shared,
    task: tokio::task::JoinHandle<()>,
}

impl Server {
    /// with an account that belongs to EMAIL and PASSWORD
    async fn start() -> Self {
        Self::start_with(Router::new()).await
    }

    async fn start_with(routes: Router) -> Self {
        let backend = Shared::default();
        backend.lock().unwrap().password = Some(PASSWORD.to_owned());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = router(backend.clone()).merge(routes);
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { url, backend, task }
    }

    fn device_names(&self) -> Vec<String> {
        let backend = self.backend.lock().unwrap();
        backend.devices.values().map(|it| it.0.clone()).collect()
    }
}

fn client(url: &str, store: &MemoryStore) -> AimeClient {
    AimeClient::new(url, Box::new(store.clone()), Box::new(|_| {}))
}

/// Logged in at a server that also has these routes
pub async fn client_of(routes: Router) -> AimeClient {
    let server = Server::start_with(routes).await;
    let client = client(&server.url, &MemoryStore::default());
    client.log_in(password_login(), "laptop").await.unwrap();
    client
}

fn password_login() -> LoginMethod {
    LoginMethod::Password {
        email: "Test@Example.com".to_owned(),
        password: PASSWORD.to_owned(),
    }
}

fn logged_in() -> AimeAuth {
    AimeAuth::LoggedIn {
        email: Some(EMAIL.to_owned()),
    }
}

const LOGGED_OUT: AimeAuth = AimeAuth::LoggedOut {
    device_removed: false,
};

#[tokio::test]
async fn login_survives_a_restart_without_the_password() {
    let server = Server::start().await;
    let store = MemoryStore::default();

    let first = client(&server.url, &store);
    assert_eq!(first.auth(), Ok(LOGGED_OUT));
    // the server knows the email in its normalized form, that one is kept
    assert_eq!(
        first.log_in(password_login(), "laptop").await,
        Ok(logged_in())
    );
    assert_eq!(server.device_names(), ["laptop"]);

    let restarted = client(&server.url, &store);
    assert_eq!(restarted.auth(), Ok(logged_in()));
    assert_eq!(restarted.account().await.unwrap().balance_microcredits, -5);
    assert_eq!(server.device_names(), ["laptop"]);
}

#[tokio::test]
async fn nothing_secret_is_stored_or_printed_besides_the_device_key() {
    let server = Server::start().await;
    let store = MemoryStore::default();
    let client = client(&server.url, &store);
    client.log_in(password_login(), "laptop").await.unwrap();

    let stored = store.device.lock().unwrap().clone().unwrap();
    assert!(!stored.contains("session-") && !stored.contains(PASSWORD));
    // a windows credential holds 2560 bytes of utf-16
    assert!(stored.len() < 1280);
    let key: DeviceKey =
        serde_json::from_value(serde_json::from_str::<Value>(&stored).unwrap()["key"].clone())
            .unwrap();
    assert_eq!(format!("{key:?}"), "DeviceKey(..)");
}

#[tokio::test]
async fn parallel_calls_renew_a_rejected_session_once() {
    let server = Server::start().await;
    let client = client(&server.url, &MemoryStore::default());
    client.log_in(password_login(), "laptop").await.unwrap();

    // expired or revoked, the server does not tell the difference
    server.backend.lock().unwrap().sessions.clear();
    let results = tokio::join!(client.account(), client.devices(), client.account());
    assert!(results.0.is_ok() && results.1.is_ok() && results.2.is_ok());
    assert_eq!(server.backend.lock().unwrap().opened_sessions, 2);
}

#[tokio::test]
async fn a_wrong_password_neither_logs_in_nor_renews_the_session() {
    let server = Server::start().await;
    let store = MemoryStore::default();
    let client = client(&server.url, &store);

    let wrong = LoginMethod::Password {
        email: EMAIL.to_owned(),
        password: "wrong password!!".to_owned(),
    };
    assert_eq!(
        client.log_in(wrong, "laptop").await,
        Err(AimeError::WrongPassword)
    );
    assert_eq!(client.auth(), Ok(LOGGED_OUT));
    assert!(server.device_names().is_empty());

    client.log_in(password_login(), "laptop").await.unwrap();
    let result = client
        .change_password("wrong password!!", "a new password")
        .await;
    assert_eq!(result, Err(AimeError::WrongPassword));
    assert_eq!(server.backend.lock().unwrap().opened_sessions, 1);
    client
        .change_password(PASSWORD, "a new password")
        .await
        .unwrap();
    assert!(client
        .create_enrollment_token("a new password")
        .await
        .is_ok());
}

#[tokio::test]
async fn sign_up_reports_what_is_wrong() {
    let server = Server::start().await;
    let client = client(&server.url, &MemoryStore::default());
    assert_eq!(
        client.sign_up(EMAIL, PASSWORD).await,
        Err(AimeError::EmailTaken)
    );

    server.backend.lock().unwrap().password = None;
    let short = client.sign_up(EMAIL, "short").await;
    let message = "password too short".to_owned();
    assert_eq!(short, Err(AimeError::Rejected { message }));
    assert_eq!(client.sign_up(EMAIL, PASSWORD).await, Ok(()));
}

#[tokio::test]
async fn a_removed_device_is_logged_out_and_told() {
    let server = Server::start().await;
    let store = MemoryStore::default();
    let events = Arc::new(Mutex::new(vec![]));
    let sink = events.clone();
    let client = AimeClient::new(
        &server.url,
        Box::new(store.clone()),
        Box::new(move |auth| sink.lock().unwrap().push(auth)),
    );
    client.log_in(password_login(), "laptop").await.unwrap();

    let mut backend = server.backend.lock().unwrap();
    backend.devices.clear();
    backend.sessions.clear();
    drop(backend);

    assert_eq!(client.account().await.unwrap_err(), AimeError::LoggedOut);
    assert_eq!(client.auth(), Ok(LOGGED_OUT));
    assert_eq!(*store.device.lock().unwrap(), None);
    let removed = AimeAuth::LoggedOut {
        device_removed: true,
    };
    assert_eq!(events.lock().unwrap().last(), Some(&removed));
}

#[tokio::test]
async fn only_the_backend_refusing_the_key_forgets_it() {
    let server = Server::start().await;
    let store = MemoryStore::default();
    client(&server.url, &store)
        .log_in(password_login(), "laptop")
        .await
        .unwrap();

    let restarted = client(&server.url, &store);
    server.backend.lock().unwrap().refuse_verify = Some("");
    let result = restarted.account().await;
    assert_eq!(result.unwrap_err(), AimeError::Server { status: 401 });
    assert_eq!(restarted.auth(), Ok(logged_in()));

    server.backend.lock().unwrap().refuse_verify = Some("unauthorized");
    let result = restarted.account().await;
    assert_eq!(result.unwrap_err(), AimeError::LoggedOut);
    assert_eq!(*store.device.lock().unwrap(), None);
}

#[tokio::test]
async fn a_404_that_is_not_about_the_device_keeps_the_login() {
    let server = Server::start().await;
    let store = MemoryStore::default();
    client(&server.url, &store)
        .log_in(password_login(), "laptop")
        .await
        .unwrap();

    let restarted = client(&server.url, &store);
    server.backend.lock().unwrap().fail_next = Some((StatusCode::NOT_FOUND, None));
    let result = restarted.account().await;
    assert_eq!(result.unwrap_err(), AimeError::Server { status: 404 });
    assert!(restarted.account().await.is_ok());
}

#[tokio::test]
async fn an_unreachable_server_keeps_the_login_until_the_user_logs_out() {
    let server = Server::start().await;
    let store = MemoryStore::default();
    client(&server.url, &store)
        .log_in(password_login(), "laptop")
        .await
        .unwrap();
    server.task.abort();
    let _ = server.task.await;

    let offline = client(&server.url, &store);
    assert_eq!(offline.account().await.unwrap_err(), AimeError::Unreachable);
    assert_eq!(offline.auth(), Ok(logged_in()));

    assert!(!offline.log_out().await.unwrap().device_removed);
    assert_eq!(offline.auth(), Ok(LOGGED_OUT));
    assert_eq!(*store.device.lock().unwrap(), None);
}

#[tokio::test]
async fn overload_is_reported_with_the_time_to_wait() {
    let server = Server::start().await;
    let client = client(&server.url, &MemoryStore::default());

    let mut login_with = async |code, retry_after| {
        server.backend.lock().unwrap().fail_next = Some((code, retry_after));
        client.log_in(password_login(), "laptop").await.unwrap_err()
    };
    let limited = login_with(StatusCode::TOO_MANY_REQUESTS, Some("7")).await;
    let retry_after_secs = 7;
    assert_eq!(limited, AimeError::RateLimited { retry_after_secs });
    let busy = login_with(StatusCode::SERVICE_UNAVAILABLE, Some("5")).await;
    let retry_after_secs = 5;
    assert_eq!(busy, AimeError::Busy { retry_after_secs });
    // a proxy without a backend
    let down = login_with(StatusCode::SERVICE_UNAVAILABLE, None).await;
    assert_eq!(down, AimeError::Server { status: 503 });
    // following it would send the password somewhere else
    let redirect = login_with(StatusCode::TEMPORARY_REDIRECT, None).await;
    assert_eq!(redirect, AimeError::Server { status: 307 });
}

#[tokio::test]
async fn a_token_enrolls_a_second_device_once() {
    let server = Server::start().await;
    let laptop = client(&server.url, &MemoryStore::default());
    laptop.log_in(password_login(), "laptop").await.unwrap();
    let token = laptop
        .create_enrollment_token(PASSWORD)
        .await
        .unwrap()
        .enrollment_token;

    let method = || LoginMethod::EnrollmentToken {
        token: format!(" {token}\n"),
    };
    let desktop = client(&server.url, &MemoryStore::default());
    assert_eq!(desktop.log_in(method(), "desktop").await, Ok(logged_in()));
    assert_eq!(laptop.devices().await.unwrap().len(), 2);

    let third = client(&server.url, &MemoryStore::default());
    let result = third.log_in(method(), "third").await;
    assert_eq!(result, Err(AimeError::InvalidEnrollmentToken));
    let again = desktop.log_in(password_login(), "desktop").await;
    assert_eq!(again, Err(AimeError::AlreadyLoggedIn));
}

#[tokio::test]
async fn logout_everywhere_also_ends_devices_that_could_renew() {
    let server = Server::start().await;
    let laptop = client(&server.url, &MemoryStore::default());
    let desktop = client(&server.url, &MemoryStore::default());
    laptop.log_in(password_login(), "laptop").await.unwrap();
    desktop.log_in(password_login(), "desktop").await.unwrap();

    assert!(laptop.log_out_everywhere().await.unwrap().device_removed);
    assert!(server.device_names().is_empty());
    assert_eq!(laptop.auth(), Ok(LOGGED_OUT));
    assert_eq!(desktop.account().await.unwrap_err(), AimeError::LoggedOut);
}

#[tokio::test]
async fn devices_are_renamed_and_removed() {
    let server = Server::start().await;
    let laptop = client(&server.url, &MemoryStore::default());
    let desktop = client(&server.url, &MemoryStore::default());
    laptop.log_in(password_login(), "laptop").await.unwrap();
    desktop.log_in(password_login(), "desktop").await.unwrap();

    let devices = laptop.devices().await.unwrap();
    let own = devices.iter().find(|it| it.current).unwrap();
    let other = devices.iter().find(|it| !it.current).unwrap();
    laptop.rename_device(own.id, "renamed").await.unwrap();
    laptop.remove_device(other.id).await.unwrap();
    assert_eq!(server.device_names(), ["renamed"]);
    let again = laptop.remove_device(other.id).await;
    assert_eq!(again, Err(AimeError::UnknownDevice));

    laptop.remove_device(own.id).await.unwrap();
    assert_eq!(laptop.auth(), Ok(LOGGED_OUT));
}

#[tokio::test]
async fn deleting_the_account_needs_the_password() {
    let server = Server::start().await;
    let client = client(&server.url, &MemoryStore::default());
    client.log_in(password_login(), "laptop").await.unwrap();

    let wrong = client.delete_account("wrong password!!").await;
    assert_eq!(wrong, Err(AimeError::WrongPassword));
    assert_eq!(client.auth(), Ok(logged_in()));
    assert_eq!(client.delete_account(PASSWORD).await, Ok(()));
    assert_eq!(client.auth(), Ok(LOGGED_OUT));
}

/// The backup keys are kept per account, also asked for after the login is gone
#[tokio::test]
async fn the_account_of_the_device_is_still_known_after_it_ended() {
    let server = Server::start().await;
    let store = MemoryStore::default();
    let first = client(&server.url, &store);
    assert_eq!(first.account_id().await, Ok(None));
    first.log_in(password_login(), "laptop").await.unwrap();

    // as an older version of the app stored the device
    let mut device: Value =
        serde_json::from_str(store.device.lock().unwrap().as_ref().unwrap()).unwrap();
    device.as_object_mut().unwrap().remove("account_id");
    *store.device.lock().unwrap() = Some(device.to_string());
    let restarted = client(&server.url, &store);
    assert_eq!(restarted.account_id().await, Ok(Some(1)));

    assert_eq!(restarted.delete_account(PASSWORD).await, Ok(()));
    assert_eq!(restarted.account_id().await, Ok(Some(1)));
}

#[tokio::test]
async fn texts_are_embedded() {
    let server = Server::start().await;
    let client = client(&server.url, &MemoryStore::default());
    let texts = ["a", "b", "c"].map(str::to_owned);
    assert_eq!(
        client.embed(&texts).await.unwrap_err(),
        AimeError::LoggedOut
    );
    client.log_in(password_login(), "laptop").await.unwrap();

    let embeddings = client.embed(&texts[..2]).await.unwrap();
    assert_eq!((embeddings.model.as_str(), embeddings.dim), ("bge", 2));
    assert_eq!(embeddings.vectors, [[0.6, 0.8], [0.6, 0.8]]);
    // a missing vector would shift all others to the wrong mail
    assert_eq!(
        client.embed(&texts).await.unwrap_err(),
        AimeError::BadResponse
    );

    server.backend.lock().unwrap().fail_next = Some((StatusCode::PAYMENT_REQUIRED, None));
    assert_eq!(
        client.embed(&texts[..2]).await.unwrap_err(),
        AimeError::OutOfCredits
    );
}

/// A browser where the user always says yes and the page answers with `code`. Counts how often it
/// was opened
fn with_browser(
    server: &Server,
    code: &'static str,
    store: &MemoryStore,
) -> (AimeClient, Arc<AtomicU32>) {
    let mut client = client(&server.url, store);
    let opened = Arc::new(AtomicU32::new(0));
    let (backend, count) = (server.backend.clone(), opened.clone());
    client.browser.open = Box::new(move |url| {
        assert_eq!(url, PASSKEY_PAGE);
        count.fetch_add(1, SeqCst);
        let begin = backend.lock().unwrap().passkey_begin.clone();
        let app = format!("http://127.0.0.1:{}/", begin["redirect_port"]);
        let state = begin["state"].as_str().unwrap().to_owned();
        tokio::spawn(async move {
            // another program guesses first
            for query in [
                "?code=evil".to_owned(),
                "?code=evil&state=guess".to_owned(),
                format!("?code={code}&state={state}"),
            ] {
                let _ = reqwest::get(format!("{app}{query}")).await;
            }
        });
        Ok(())
    });
    (client, opened)
}

#[tokio::test]
async fn a_passkey_logs_in() {
    let server = Server::start().await;
    let store = MemoryStore::default();
    let (client, opened) = with_browser(&server, "right", &store);
    assert_eq!(client.passkeys_offered().await, Ok(true));
    let result = client.log_in(LoginMethod::Passkey, "laptop").await;
    assert_eq!(result, Ok(logged_in()));
    assert_eq!(server.device_names(), ["laptop"]);

    let again = client.log_in(LoginMethod::Passkey, "laptop").await;
    assert_eq!(again, Err(AimeError::AlreadyLoggedIn));
    assert_eq!(opened.load(SeqCst), 1);
}

#[tokio::test]
async fn a_passkey_code_the_server_refuses_does_not_log_in() {
    let server = Server::start().await;
    let store = MemoryStore::default();
    let (client, _) = with_browser(&server, "of-another-login", &store);
    let result = client.log_in(LoginMethod::Passkey, "laptop").await;
    assert_eq!(result, Err(AimeError::PasskeyRefused));
    assert_eq!(client.auth(), Ok(LOGGED_OUT));

    server.backend.lock().unwrap().passkeys_off = true;
    assert_eq!(client.passkeys_offered().await, Ok(false));
}

#[tokio::test]
async fn only_web_pages_are_opened() {
    let server = Server::start().await;
    let mut client = client(&server.url, &MemoryStore::default());
    client.browser.open = Box::new(|url| panic!("opened {url}"));
    for link in [
        "file:///C:/Windows/System32/calc.exe",
        "C:\\Windows\\System32\\calc.exe",
        "ms-settings:",
        "javascript:alert(1)",
        "http://aime.example.com/v1/passkey#ticket",
        "http://localhost.example.com/v1/passkey#ticket",
        "",
    ] {
        server.backend.lock().unwrap().passkey_link = Some(link);
        let result = client.log_in(LoginMethod::Passkey, "laptop").await;
        assert_eq!(result, Err(AimeError::BadResponse), "{link}");
    }
}

#[tokio::test]
async fn waiting_for_the_browser_can_be_cancelled() {
    let server = Server::start().await;
    let mut client = client(&server.url, &MemoryStore::default());
    let opened = Arc::new(tokio::sync::Notify::new());
    let signal = opened.clone();
    client.browser.open = Box::new(move |_| {
        signal.notify_one();
        Ok(())
    });

    let (result, ()) = tokio::join!(client.log_in(LoginMethod::Passkey, "laptop"), async {
        opened.notified().await;
        client.cancel_passkey();
    });
    assert_eq!(result, Err(AimeError::Cancelled));

    // the button again after the page was closed by accident: only the last one waits
    let (first, second) = tokio::join!(client.log_in(LoginMethod::Passkey, "laptop"), async {
        opened.notified().await;
        tokio::join!(client.log_in(LoginMethod::Passkey, "laptop"), async {
            opened.notified().await;
            client.cancel_passkey();
        })
        .0
    });
    assert_eq!(first, Err(AimeError::Cancelled));
    assert_eq!(second, Err(AimeError::Cancelled));

    client.browser.open = Box::new(|_| Err(std::io::ErrorKind::NotFound.into()));
    let result = client.log_in(LoginMethod::Passkey, "laptop").await;
    assert_eq!(result, Err(AimeError::Browser));
}

#[tokio::test]
async fn passkeys_are_added_renamed_and_deleted() {
    let server = Server::start().await;
    let store = MemoryStore::default();
    let (client, opened) = with_browser(&server, "right", &store);
    client.log_in(password_login(), "laptop").await.unwrap();

    let wrong = client.add_passkey("phone", "wrong password!!").await;
    assert_eq!(wrong, Err(AimeError::WrongPassword));
    assert_eq!(opened.load(SeqCst), 0);
    assert_eq!(client.add_passkey("phone", PASSWORD).await, Ok(()));

    let passkeys = client.passkeys().await.unwrap();
    assert_eq!(passkeys.len(), 1);
    client.rename_passkey(passkeys[0].id, "key").await.unwrap();
    assert_eq!(client.passkeys().await.unwrap()[0].name, "key");
    let wrong = client
        .delete_passkey(passkeys[0].id, "wrong password!!")
        .await;
    assert_eq!(wrong, Err(AimeError::WrongPassword));
    client
        .delete_passkey(passkeys[0].id, PASSWORD)
        .await
        .unwrap();
    assert!(client.passkeys().await.unwrap().is_empty());
}

#[tokio::test]
async fn backups_are_sent_and_fetched_as_they_are() {
    let server = Server::start().await;
    let client = client(&server.url, &MemoryStore::default());
    client.log_in(password_login(), "laptop").await.unwrap();
    // the upload has to renew the session, and then send the file from the start again
    server.backend.lock().unwrap().sessions.clear();

    let dir = TestDir::new();
    let blob: Vec<u8> = (0..1_000_000).map(|i| (i / 256 + i) as u8).collect();
    let mut backup = NewBackup {
        file: dir.0.join("blob"),
        version: 1,
        meta: r#"{"nonce":"abc"}"#.to_owned(),
        checksum: "0123".to_owned(),
    };
    std::fs::write(&backup.file, &blob).unwrap();
    let seen = Mutex::new(Vec::new());
    let progress = |done| seen.lock().unwrap().push(done);
    client.upload_backup(&backup, &progress).await.unwrap();
    assert_eq!(seen.lock().unwrap().last(), Some(&1_000_000));
    {
        let backend = server.backend.lock().unwrap();
        let (headers, body) = &backend.backups[0];
        assert!(*body == blob);
        assert_eq!(headers["content-length"], "1000000");
        assert_eq!(headers["x-backup-version"], "1");
        assert_eq!(headers["x-backup-meta"], "{\"nonce\":\"abc\"}");
        assert_eq!(headers["x-backup-checksum"], "0123");
    }

    backup.meta = r#"{"cut":true}"#.to_owned();
    client.upload_backup(&backup, &|_| {}).await.unwrap();
    let list = client.backups().await.unwrap();
    assert_eq!((list.backups.len(), list.next_version), (2, 3));
    assert_eq!(list.backups[0].meta, json!({ "nonce": "abc" }));

    let to = dir.0.join("downloaded");
    let seen = Mutex::new(0);
    let progress = |done| *seen.lock().unwrap() = done;
    client.download_backup(0, &to, &progress).await.unwrap();
    assert!(std::fs::read(&to).unwrap() == blob);
    assert_eq!(*seen.lock().unwrap(), 1_000_000);

    let cut_off = client.download_backup(1, &to, &|_| {}).await;
    assert_eq!(cut_off, Err(AimeError::Unreachable));
    let unknown = client.download_backup(5, &to, &|_| {}).await;
    assert_eq!(unknown, Err(AimeError::BackupGone));
    // gone already is as good as deleted
    assert_eq!(client.delete_backup(5).await, Ok(()));
}

#[tokio::test]
async fn a_refused_upload_says_why() {
    let server = Server::start().await;
    let client = client(&server.url, &MemoryStore::default());
    client.log_in(password_login(), "laptop").await.unwrap();
    let dir = TestDir::new();
    let backup = NewBackup {
        file: dir.0.join("blob"),
        version: 1,
        meta: "{}".to_owned(),
        checksum: String::new(),
    };
    let missing = client.upload_backup(&backup, &|_| {}).await;
    assert_eq!(missing, Err(AimeError::Disk));

    std::fs::write(&backup.file, "blob").unwrap();
    for (code, message, error) in [
        (402, "insufficient credits", AimeError::OutOfCredits),
        (
            409,
            "backup limit reached, delete one first",
            AimeError::BackupLimit,
        ),
        (
            409,
            "backup limit of 5 GB per account reached, delete one first",
            AimeError::AccountFull,
        ),
        (
            409,
            "version is not the next one, list again",
            AimeError::BackupConflict,
        ),
        (411, "", AimeError::Server { status: 411 }),
        (413, "backup too large, max 5 MB", AimeError::BackupTooBig),
        (
            429,
            "an upload is already running",
            AimeError::RateLimited {
                retry_after_secs: 10,
            },
        ),
        (507, "server storage is full", AimeError::ServerFull),
    ] {
        let code = StatusCode::from_u16(code).unwrap();
        server.backend.lock().unwrap().refuse_uploads = Some((code, message));
        let refused = client.upload_backup(&backup, &|_| {}).await;
        assert_eq!(refused, Err(error));
    }
    server.task.abort();
}

#[tokio::test]
async fn a_key_that_cannot_be_saved_leaves_no_device_behind() {
    let server = Server::start().await;
    let store = MemoryStore {
        broken: true,
        ..MemoryStore::default()
    };
    let client = client(&server.url, &store);
    let result = client.log_in(password_login(), "laptop").await;
    assert_eq!(result, Err(AimeError::Keyring));
    assert!(server.device_names().is_empty());
    assert_eq!(client.auth(), Ok(LOGGED_OUT));
}

/// Logged in with a new account on the backend at `AIME_E2E_URL`
pub async fn real_client() -> AimeClient {
    let url = std::env::var("AIME_E2E_URL").expect("AIME_E2E_URL");
    let unique = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
    let email = format!("e2e-{unique}@example.com");
    let client = client(&url, &MemoryStore::default());
    client.sign_up(&email, PASSWORD).await.unwrap();
    let password = PASSWORD.to_owned();
    let login = LoginMethod::Password { email, password };
    client.log_in(login, "laptop").await.unwrap();
    client
}

/// The whole flow against a real backend with BILLING_ENFORCE=false:
/// `AIME_E2E_URL=http://localhost:8080 cargo test --lib aime -- --ignored`
#[tokio::test]
#[ignore = "needs a running backend"]
async fn end_to_end_with_a_real_backend() {
    let url = std::env::var("AIME_E2E_URL").expect("AIME_E2E_URL");
    let unique = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
    let email = format!("e2e-{unique}@example.com");
    let login = |password: &str| LoginMethod::Password {
        email: email.clone(),
        password: password.to_owned(),
    };
    let logged_in = AimeAuth::LoggedIn {
        email: Some(email.clone()),
    };

    let store = MemoryStore::default();
    let laptop = client(&url, &store);
    laptop.sign_up(&email, PASSWORD).await.unwrap();
    let again = laptop.sign_up(&email, PASSWORD).await;
    assert_eq!(again, Err(AimeError::EmailTaken));
    let wrong = laptop.log_in(login("wrong password!!"), "laptop").await;
    assert_eq!(wrong, Err(AimeError::WrongPassword));
    let result = laptop.log_in(login(PASSWORD), "laptop").await;
    assert_eq!(result.as_ref(), Ok(&logged_in));

    // a restart opens a new session with the stored key
    let laptop = client(&url, &store);
    assert_eq!(laptop.account().await.unwrap().email, email);
    assert_eq!(laptop.usage(30).await.unwrap().total.calls, 0);

    let texts = ["your invoice is due", "nice weather today"].map(str::to_owned);
    let embeddings = laptop.embed(&texts).await.unwrap();
    assert_eq!(embeddings.vectors.len(), 2);
    assert_eq!(laptop.usage(30).await.unwrap().total.calls, 1);

    let token = laptop
        .create_enrollment_token(PASSWORD)
        .await
        .unwrap()
        .enrollment_token;
    let desktop = client(&url, &MemoryStore::default());
    let method = LoginMethod::EnrollmentToken { token };
    assert_eq!(desktop.log_in(method, "desktop").await, Ok(logged_in));

    // the server ends the session of the desktop here, which renews it
    let new_password = "even more correct horse";
    laptop
        .change_password(PASSWORD, new_password)
        .await
        .unwrap();
    let devices = desktop.devices().await.unwrap();
    assert_eq!(devices.len(), 2);
    let own = devices.iter().find(|it| it.current).unwrap();
    assert_eq!(own.name, "desktop");
    laptop.rename_device(own.id, "renamed").await.unwrap();
    laptop.remove_device(own.id).await.unwrap();
    assert_eq!(desktop.account().await.unwrap_err(), AimeError::LoggedOut);

    assert!(laptop.log_out_everywhere().await.unwrap().device_removed);
    laptop.log_in(login(new_password), "laptop").await.unwrap();
    assert_eq!(laptop.devices().await.unwrap().len(), 1);
    laptop.delete_account(new_password).await.unwrap();
    let gone = laptop.log_in(login(new_password), "laptop").await;
    assert_eq!(gone, Err(AimeError::WrongPassword));
}

/// Opens the system browser, where the passkey has to be made and then used. A program in
/// AIME_E2E_BROWSER gets the links instead if there is one:
/// `AIME_E2E_URL=http://localhost:8080 cargo test --lib passkey -- --ignored`
#[tokio::test]
#[ignore = "needs a running backend with passkeys and someone at the browser"]
async fn end_to_end_with_a_passkey() {
    let url = std::env::var("AIME_E2E_URL").expect("AIME_E2E_URL");
    let unique = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
    let email = format!("e2e-passkey-{unique}@example.com");
    let client = || {
        let mut client = client(&url, &MemoryStore::default());
        if let Ok(browser) = std::env::var("AIME_E2E_BROWSER") {
            client.browser.open = Box::new(move |url| {
                let mut command = std::process::Command::new(&browser);
                command.arg(url).spawn().map(|_| ())
            });
        }
        client
    };

    let laptop = client();
    assert_eq!(laptop.passkeys_offered().await, Ok(true));
    laptop.sign_up(&email, PASSWORD).await.unwrap();
    let login = LoginMethod::Password {
        email: email.clone(),
        password: PASSWORD.to_owned(),
    };
    laptop.log_in(login, "laptop").await.unwrap();
    laptop.add_passkey("e2e", PASSWORD).await.unwrap();

    let desktop = client();
    let logged_in = AimeAuth::LoggedIn { email: Some(email) };
    let result = desktop.log_in(LoginMethod::Passkey, "desktop").await;
    assert_eq!(result, Ok(logged_in));
    assert_eq!(laptop.devices().await.unwrap().len(), 2);

    let passkeys = desktop.passkeys().await.unwrap();
    assert!(passkeys.len() == 1 && passkeys[0].last_used.is_some());
    desktop
        .delete_passkey(passkeys[0].id, PASSWORD)
        .await
        .unwrap();
    laptop.delete_account(PASSWORD).await.unwrap();
}
