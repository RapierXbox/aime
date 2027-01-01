#![allow(unused)]

use crate::error::SqlxError;
use email::gmail;
use log::{debug, error, warn};
use serde::{Deserialize, Serialize};
use specta::Type;
use sqlx::{
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous},
    ConnectOptions,
};
use std::{fs, time::Duration};
use tauri::{async_runtime, App, Manager};
use tauri_specta::{collect_commands, collect_events, Builder};
use thiserror::Error;

#[cfg(debug_assertions)]
use specta_typescript::Typescript;

mod ai;
mod aime;
mod backup;
mod email;
pub mod error;
mod jobs;
mod loopback;
mod search;
mod secret_store;

pub use error::AppError;

/// The keyring service name used for storing Gmail refresh tokens.
pub const KEYRING_SERVICE: &str = "aime";

/// Tells the frontend which cached queries are stale.
/// Message-level events cover all messages of an account, not single messages.
#[derive(specta::Type, Debug, Clone, PartialEq, Serialize, Deserialize, tauri_specta::Event)]
pub enum InvalidateEvent {
    GetMessage { account_id: String },
    ListMessages { account_id: String },
    Accounts,
    DraftsChanged { account_id: String },
}

impl InvalidateEvent {
    /// push `self` unless already present
    // ponytail: linear search, fine for the handful of events a sync produces
    pub fn add_to(self, events: &mut Vec<InvalidateEvent>) {
        if !events.contains(&self) {
            events.push(self);
        }
    }
}

fn command_builder() -> Builder<tauri::Wry> {
    Builder::<tauri::Wry>::new()
        // Then register them (separated by a comma)
        .commands(collect_commands![
            gmail::register_gmail_account,
            gmail::mock::dev_set_mailbox,
            jobs::subscribe_jobs,
            email::email_list_accounts,
            email::dev_email_full_sync,
            email::email_sync,
            email::list_messages,
            email::get_message,
            email::set_message_read,
            email::drafts::create_draft,
            email::drafts::list_drafts,
            email::drafts::get_draft,
            email::drafts::save_draft,
            email::drafts::sync_drafts,
            email::drafts::resolve_draft_conflict,
            email::drafts::delete_draft,
            email::drafts::send_draft,
            email::drafts::resolve_send_attempt,
            email::drafts::open_gmail,
            aime::aime_auth,
            aime::aime_sign_up,
            aime::aime_log_in,
            aime::aime_log_out,
            aime::aime_log_out_everywhere,
            aime::aime_account,
            aime::aime_usage,
            aime::aime_passkeys_offered,
            aime::aime_list_passkeys,
            aime::aime_add_passkey,
            aime::aime_cancel_passkey,
            aime::aime_rename_passkey,
            aime::aime_delete_passkey,
            aime::aime_list_devices,
            aime::aime_rename_device,
            aime::aime_remove_device,
            aime::aime_create_enrollment_token,
            aime::aime_change_password,
            aime::aime_delete_account,
            search::search_index,
            search::search_set_enabled,
            search::search_resume,
            search::search_mail,
            backup::backup_status,
            backup::backup_new_key,
            backup::backup_keep_new_key,
            backup::backup_enter_key,
            backup::backup_forget_key,
            backup::backup_claim_key,
            backup::backup_forget_old_key,
            backup::backup_remove_local,
            backup::backup_list,
            backup::backup_create,
            backup::backup_restore,
            backup::backup_delete,
            backup::backup_use_copy,
            backup::backup_delete_copy,
            ai::ai_providers,
            ai::ai_save_provider,
            ai::ai_delete_provider,
            ai::ai_models,
            ai::ai_settings,
            ai::ai_save_settings,
            ai::ai_chatgpt_log_in,
            ai::ai_chatgpt_cancel,
            ai::list_chats,
            ai::get_chat,
            ai::send_chat_message,
            ai::continue_chat,
            ai::answer_approval,
            ai::answer_proposal,
            ai::stop_chat,
            ai::set_chat_mode,
            ai::delete_chat
        ])
        .events(collect_events![
            InvalidateEvent,
            jobs::Job,
            aime::AimeAuth,
            search::SearchIndex,
            backup::BackupActivity,
            ai::chat::ChatEvent
        ])
        .constant("JOB_HISTORY", jobs::HISTORY)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = command_builder();

    #[cfg(debug_assertions)] // <- Only export on non-release builds
    builder
        .export(Typescript::default(), "../src/bindings.ts")
        .expect("Failed to export typescript bindings");

    let invoke_handler = builder.invoke_handler();

    let mut app = tauri::Builder::default();
    // first, so that a second start ends before anything touches the database
    #[cfg(desktop)]
    {
        app = app.plugin(tauri_plugin_single_instance::init(|app, _, _| {
            show_main_window(app)
        }));
    }
    app.plugin(tauri_plugin_keyring::init())
        // run the setup fn below
        .setup(move |app| {
            builder.mount_events(app);
            setup(app)
        })
        .invoke_handler(invoke_handler)
        .build(tauri::generate_context!())
        .expect("error while running tauri application")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                ai::shutdown(app);
            }
        });
}

/// A second start only brings the window of this one to the front
#[cfg(desktop)]
fn show_main_window(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    // a minimized window does not come to the front by getting the focus
    for result in [window.unminimize(), window.show(), window.set_focus()] {
        result
            .inspect_err(|e| warn!("could not show the window: {e}"))
            .ok();
    }
}

pub type DbPool = sqlx::sqlite::SqlitePool;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!();

fn setup(app: &mut App) -> Result<(), Box<dyn std::error::Error>> {
    // add level filter info  for debug builds
    if cfg!(debug_assertions) {
        app.handle().plugin(
            tauri_plugin_log::Builder::default()
                .level(log::LevelFilter::Info)
                .format(|out, message, record| {
                    out.finish(format_args!(
                        "[{} {} {} {}:{}] {}",
                        chrono::Local::now().format("%H:%M:%S%.3f"),
                        record.level(),
                        record.target(),
                        record.file().unwrap_or("?"),
                        record.line().unwrap_or(0),
                        message
                    ))
                })
                .build(),
        )?;
    }

    app.manage(jobs::Jobs::new(app.handle().clone()));

    #[cfg(desktop)]
    if tauri::is_dev() {
        add_dev_menu(app.handle())?;
    }

    // --- db setup
    let sqlx_dir = app.path().app_data_dir()?.join("aime.sqlite");
    if let Some(parent) = sqlx_dir.parent() {
        fs::create_dir_all(parent)?;
    }
    let path_str = sqlx_dir.to_str().ok_or(AppError::MissingDbPath)?;
    debug!("db_path={path_str:?}");

    // changes to another copy of the database if a restore was confirmed before the restart
    let backup_dir = sqlx_dir.with_file_name("backup");
    let restored = async_runtime::block_on(backup::files::change_database(&sqlx_dir, &backup_dir));

    // connect_lazy needs an async context
    let pres: Result<_, AppError> = async_runtime::block_on(async {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .acquire_timeout(Duration::from_secs(5))
            .connect_lazy_with(
                SqliteConnectOptions::new()
                    .filename(sqlx_dir)
                    .create_if_missing(true)
                    .foreign_keys(true)
                    .journal_mode(SqliteJournalMode::Wal)
                    .synchronous(SqliteSynchronous::Normal)
                    .optimize_on_close(true, None),
            );

        MIGRATOR.run(&pool).await.map_err(|e| {
            error!("Failed to run migrations: {e:?}");
            SqlxError::Other
        })?;
        Ok(pool)
    });

    let pool = pres?;
    async_runtime::block_on(email::drafts::store::Store(pool.clone()).recover_pending())?;

    // setup the email handling
    email::setup(app, &pool)?;

    app.manage(pool);

    aime::setup(app);
    search::setup(app);
    backup::setup(app, backup_dir, restored.err());
    ai::setup(app);

    Ok(())
}

/// Adds "Dev > Dev Window" to the app menu. The page is only served by the dev server.
#[cfg(desktop)]
fn add_dev_menu(app: &tauri::AppHandle) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem, Submenu};

    let item = MenuItem::with_id(
        app,
        "devtools",
        "Dev Window",
        true,
        Some("CmdOrCtrl+Shift+D"),
    )?;
    let menu = Menu::default(app)?;
    menu.append(&Submenu::with_items(app, "Dev", true, &[&item])?)?;
    app.set_menu(menu)?;

    app.on_menu_event(|app, event| {
        if event.id() != "devtools" {
            return;
        }
        // creating a window inside an event handler deadlocks on Windows
        let app = app.clone();
        async_runtime::spawn(async move {
            if let Err(e) = open_dev_window(&app) {
                error!("failed to open the dev window: {e:?}");
            }
        });
    });
    Ok(())
}

#[cfg(desktop)]
fn open_dev_window(app: &tauri::AppHandle) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window("devtools") {
        window.unminimize()?;
        return window.set_focus();
    }
    let url = tauri::WebviewUrl::App("devtools.html".into());
    tauri::WebviewWindowBuilder::new(app, "devtools", url)
        .title("aime devtools")
        .inner_size(420.0, 880.0)
        .min_inner_size(380.0, 0.0)
        .build()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::InvalidateEvent;

    #[test]
    fn export_bindings() {
        super::command_builder()
            .export(
                specta_typescript::Typescript::default(),
                concat!(env!("CARGO_MANIFEST_DIR"), "/../src/bindings.ts"),
            )
            .unwrap();
    }

    #[test]
    fn invalidate_event_add_to_dedups() {
        let mut events = vec![];
        InvalidateEvent::Accounts.add_to(&mut events);
        InvalidateEvent::Accounts.add_to(&mut events);
        InvalidateEvent::ListMessages {
            account_id: "1".into(),
        }
        .add_to(&mut events);
        InvalidateEvent::ListMessages {
            account_id: "2".into(),
        }
        .add_to(&mut events);
        InvalidateEvent::ListMessages {
            account_id: "1".into(),
        }
        .add_to(&mut events);
        assert_eq!(
            events,
            vec![
                InvalidateEvent::Accounts,
                InvalidateEvent::ListMessages {
                    account_id: "1".into()
                },
                InvalidateEvent::ListMessages {
                    account_id: "2".into()
                },
            ]
        );
    }
}
