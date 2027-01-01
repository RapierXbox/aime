//! What a chat consists of, as it is stored and as the frontend shows it

use serde::{Deserialize, Serialize};
use specta::Type;
use specta_typescript::Number;
use tauri_specta::Event;

use super::AiError;
use crate::email::drafts::model::DraftFields;

/// How much a model thinks before it answers. Which of these a model knows is up to its provider.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Type)]
pub enum Effort {
    Off,
    Low,
    Medium,
    High,
    XHigh,
    Max,
}

/// The one route of a run. A failure never moves mail to another one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct ModelChoice {
    /// id of the [`super::provider::Provider`]
    pub provider: String,
    pub model: String,
    /// `None` leaves it to the provider
    pub effort: Option<Effort>,
}

/// What a chat may do on its own
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Type, sqlx::Type)]
pub enum PermissionMode {
    ReadOnly,
    /// everything that changes mail waits for the user
    Ask,
    /// a second look of the model decides about changes that can be undone, sending always asks
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Type, sqlx::Type)]
pub enum ChatStatus {
    Idle,
    Working,
    /// ended with calls that wait for the user
    NeedsApproval,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct ChatSummary {
    pub id: String,
    pub title: String,
    pub mode: PermissionMode,
    pub status: ChatStatus,
    /// mentioned or read in this chat, not all it has only listed
    pub mails: Vec<MailRef>,
    /// drafts of this chat that were neither sent nor deleted
    pub open_drafts: u32,
    /// unix time in milliseconds
    #[specta(type = Number)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct Chat {
    pub summary: ChatSummary,
    /// everything the text can cite as `[m<n>]`
    pub mails: Vec<MailRef>,
    pub messages: Vec<ChatMessage>,
}

/// A mail as this chat knows it, `m<n>` for the model
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct MailRef {
    pub n: u32,
    pub account_id: String,
    pub message_id: String,
    pub subject: Option<String>,
    pub from: Option<String>,
    #[specta(type = Option<Number>)]
    pub date: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Type)]
pub enum Role {
    User,
    Assistant,
}

/// A message of the user or one step of the model. A step that calls tools is followed by the next.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ChatMessage {
    pub seq: u32,
    /// Grows with every change, so an old copy never replaces a newer one. Starts again when a step is
    /// done again, `created_at` is newer then.
    pub rev: u32,
    pub role: Role,
    pub parts: Vec<Part>,
    /// who wrote it, `None` for the user
    pub model: Option<ModelChoice>,
    /// why the step did not end by itself
    pub problem: Option<AiError>,
    #[specta(type = Number)]
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type")]
pub enum Part {
    Text {
        text: String,
        /// what the same model wants back unchanged
        #[specta(skip)]
        replay: Option<String>,
    },
    /// text the user pasted, shown as a chip
    Paste {
        text: String,
    },
    /// a direction the user picked. The model wrote it, so it does not count as their own words
    Picked {
        text: String,
    },
    /// a mail the user mentioned, by its number in this chat
    Mail {
        n: u32,
    },
    Thinking {
        text: String,
        /// the same, but only while the turn goes on
        #[specta(skip)]
        replay: Option<String>,
    },
    Tool(ToolCall),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// a json object once the model is done writing
    pub input: String,
    pub state: ToolState,
    /// what the frontend draws, made and checked here and not by the model
    pub view: Option<View>,
    /// what the model gets back
    #[specta(skip)]
    pub output: Option<String>,
    #[specta(skip)]
    pub replay: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type")]
pub enum ToolState {
    /// the model still writes the input
    Writing,
    /// was not looked at yet
    Pending,
    NeedsApproval {
        /// why the automatic check did not let it through
        reason: Option<String>,
    },
    /// the user said yes, it runs as soon as all calls of the step are decided
    Approved,
    /// after a crash nobody knows if it happened, so it is never run again
    Running,
    Done,
    Denied,
    Failed {
        message: String,
    },
}

const UNKNOWN: &str = "This was interrupted. It may or may not have happened.";

/// The blocks a chat can show. The model only fills in text and picks mails and drafts by number.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type")]
pub enum View {
    /// a mailbox was listed
    Listed { mailbox: String, count: u32 },
    /// mails were read
    Read { mails: Vec<u32> },
    /// mails with a reason for each
    Mails { cards: Vec<MailCard> },
    /// ways to answer, picking one sends it as the next message
    Directions { directions: Vec<Direction> },
    /// a draft of this chat, its content comes from the draft itself
    Draft {
        account_id: String,
        draft_id: String,
    },
    /// a change to a draft that the user edited in the meantime, they decide which one stays
    Proposal {
        account_id: String,
        draft_id: String,
        fields: DraftFields,
        /// `None` until the user decided
        accepted: Option<bool>,
    },
    /// mark as read or unread
    MarkRead { mails: Vec<u32>, read: bool },
    /// exactly what is sent if the user agrees
    Send {
        draft_id: String,
        from: String,
        fields: DraftFields,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct MailCard {
    pub n: u32,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct Direction {
    pub title: String,
    pub detail: String,
}

/// What the composer sends, mails by their real id since they may be new to the chat
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(tag = "type")]
pub enum NewPart {
    Text {
        text: String,
    },
    Paste {
        text: String,
    },
    Picked {
        text: String,
    },
    Mail {
        account_id: String,
        message_id: String,
    },
}

/// Follows all chats, one kind of event keeps them in order
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
#[serde(tag = "type")]
pub enum ChatEvent {
    Changed {
        chat: ChatSummary,
    },
    // ponytail: the whole message every time, at most 25 times a second. Send only what was added if
    // answers get long enough for that to be slow
    Message {
        chat_id: String,
        message: ChatMessage,
    },
    /// new or changed, the others stay
    Mails {
        chat_id: String,
        mails: Vec<MailRef>,
    },
    Deleted {
        chat_id: String,
    },
}

impl ToolCall {
    pub fn settle(&mut self, state: ToolState, view: Option<View>, output: Option<String>) {
        self.state = state;
        self.view = view.or(self.view.take());
        self.output = output;
    }

    /// It was on its way when something broke
    pub fn interrupted(&mut self) {
        let message = UNKNOWN.to_owned();
        let output = Some(message.clone());
        self.settle(ToolState::Failed { message }, None, output);
    }
}

impl ChatMessage {
    /// Without what only the model needs
    pub fn for_frontend(&self) -> Self {
        let mut message = self.clone();
        for part in &mut message.parts {
            match part {
                Part::Text { replay, .. } | Part::Thinking { replay, .. } => *replay = None,
                Part::Tool(call) => {
                    call.output = None;
                    call.replay = None;
                }
                _ => {}
            }
        }
        message
    }

    pub fn calls(&self) -> impl Iterator<Item = &ToolCall> {
        self.parts.iter().filter_map(|part| match part {
            Part::Tool(call) => Some(call),
            _ => None,
        })
    }

    pub fn calls_mut(&mut self) -> impl Iterator<Item = &mut ToolCall> {
        self.parts.iter_mut().filter_map(|part| match part {
            Part::Tool(call) => Some(call),
            _ => None,
        })
    }

    pub fn needs_approval(&self) -> bool {
        self.calls()
            .any(|it| matches!(it.state, ToolState::NeedsApproval { .. }))
    }
}
