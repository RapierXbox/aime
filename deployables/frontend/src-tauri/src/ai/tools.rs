//! What a model can do with the mail of the user
//!
//! The model names mails and drafts by their number in the chat (`m3`, `d1`), so it can only touch what
//! the chat has shown it, and never learns ids or accounts it could mix up.

use std::collections::BTreeMap;

use async_trait::async_trait;
use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use super::{
    chat::{Direction, MailCard, MailRef, View},
    permission::Access,
    store::Store,
    wire::ToolSpec,
    AiError,
};
use crate::{
    email::{
        self,
        drafts::{
            self,
            model::{parse_addresses, text_to_html, ComposeMode, Draft, DraftFields},
        },
        gmail::repo::GmailRepo,
        repo::Message,
        MailBox,
    },
    search::text::{first_chars, is_invisible, readable, MailText},
    AppError,
};

/// In characters. A small local model has room for about 50000 in the whole chat.
const MAX_MAIL: usize = 8_000;
const MAX_READ: usize = 24_000;
const MAX_MAILS: usize = 10;
const MAX_LISTED: usize = 50;
/// What Gmail takes in one request
const MAX_MARKED: usize = 1000;
/// Pages of 100 that are looked through for unread mail
// ponytail: walks the pages of the mail list, a query of its own if old unread mail matters
const MAX_PAGES: u32 = 20;

/// Says what went wrong, to the model and to the user
type Result<T> = std::result::Result<T, String>;

/// The parts of the app that reach Gmail
#[async_trait]
pub trait Mailbox: Send + Sync {
    async fn create_draft(
        &self,
        account_id: i64,
        mode: ComposeMode,
        source: Option<String>,
    ) -> std::result::Result<Draft, AppError>;
    async fn save_draft(
        &self,
        draft: &Draft,
        fields: DraftFields,
    ) -> std::result::Result<Draft, AppError>;
    async fn send_draft(&self, draft: &Draft) -> std::result::Result<Draft, AppError>;
    /// All of them or none, they are one request
    async fn set_read(
        &self,
        account_id: i64,
        ids: &[String],
        read: bool,
    ) -> std::result::Result<(), AppError>;
}

/// The same way the buttons of the app go, so everything that shows mail hears about it
#[async_trait]
impl Mailbox for AppHandle {
    async fn create_draft(
        &self,
        account_id: i64,
        mode: ComposeMode,
        source: Option<String>,
    ) -> std::result::Result<Draft, AppError> {
        let account_id = account_id.to_string();
        drafts::create_draft(
            account_id,
            mode,
            source,
            self.state(),
            self.state(),
            self.clone(),
        )
        .await
    }

    async fn save_draft(
        &self,
        draft: &Draft,
        fields: DraftFields,
    ) -> std::result::Result<Draft, AppError> {
        drafts::save_draft(
            draft.id.clone(),
            draft.revision,
            fields,
            self.state(),
            self.clone(),
        )
        .await
    }

    async fn send_draft(&self, draft: &Draft) -> std::result::Result<Draft, AppError> {
        let id = draft.id.clone();
        drafts::send_draft(id, draft.revision, self.state(), self.state(), self.clone()).await
    }

    async fn set_read(
        &self,
        account_id: i64,
        ids: &[String],
        read: bool,
    ) -> std::result::Result<(), AppError> {
        email::set_messages_read(account_id, ids, read, &self.state(), self).await
    }
}

/// A call with its input checked
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    ListMail(ListMail),
    ReadMail(ReadMail),
    ShowMails(ShowMails),
    SuggestDirections(SuggestDirections),
    ReadDraft(OneDraft),
    CreateDraft(CreateDraft),
    EditDraft(EditDraft),
    MarkRead(MarkRead),
    SendDraft(OneDraft),
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ListMail {
    mailbox: MailboxName,
    #[serde(default)]
    unread_only: bool,
    limit: Option<usize>,
    #[serde(default)]
    skip: usize,
    /// address of one account
    account: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum MailboxName {
    Inbox,
    Sent,
    Starred,
    Trash,
    Spam,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ReadMail {
    mails: Vec<MailId>,
    #[serde(default)]
    whole_thread: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ShowMails {
    mails: Vec<ShownMail>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct ShownMail {
    mail: MailId,
    #[serde(default)]
    note: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SuggestDirections {
    directions: Vec<Suggested>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct Suggested {
    title: String,
    #[serde(default)]
    detail: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct OneDraft {
    draft: DraftId,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum DraftKind {
    New,
    Reply,
    ReplyAll,
    Forward,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CreateDraft {
    kind: DraftKind,
    mail: Option<MailId>,
    account: Option<String>,
    #[serde(flatten)]
    text: DraftText,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct EditDraft {
    draft: DraftId,
    #[serde(flatten)]
    text: DraftText,
}

/// Plain text only. Html in a draft can load a picture from anywhere, and that tells the other side
/// what is in the address of the picture.
#[derive(Debug, Clone, PartialEq, Deserialize)]
struct DraftText {
    to: Option<String>,
    cc: Option<String>,
    bcc: Option<String>,
    subject: Option<String>,
    body: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct MarkRead {
    mails: Vec<MailId>,
    read: bool,
}

/// `m3`
#[derive(Debug, Clone, Copy, PartialEq)]
struct MailId(u32);
/// `d1`
#[derive(Debug, Clone, Copy, PartialEq)]
struct DraftId(u32);

fn numbered<'de, D: Deserializer<'de>>(
    deserializer: D,
    prefix: char,
) -> std::result::Result<u32, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Id {
        Text(String),
        Number(u32),
    }
    // small models leave out the letter or keep the brackets of a citation
    match Id::deserialize(deserializer)? {
        Id::Number(n) => Ok(n),
        Id::Text(id) => id
            .trim_matches(['[', ']', ' '])
            .trim_start_matches(prefix)
            .parse()
            .map_err(|_| serde::de::Error::custom(format!("ids look like \"{prefix}1\""))),
    }
}

impl<'de> Deserialize<'de> for MailId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        numbered(deserializer, 'm').map(Self)
    }
}

impl<'de> Deserialize<'de> for DraftId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        numbered(deserializer, 'd').map(Self)
    }
}

/// The same for every chat and mode. Providers check that the tools of a chat do not change, so what a
/// mode forbids is refused when it is called.
pub fn specs() -> Vec<ToolSpec> {
    let object = |properties: Value, required: &[&str]| json!({ "type": "object", "properties": properties, "required": required, "additionalProperties": false });
    let text = |description: &str| json!({ "type": "string", "description": description });
    let mail_ids =
        json!({ "type": "array", "items": { "type": "string" }, "description": "Ids like \"m3\"" });
    let addresses = "Comma separated, like: Jane Doe <jane@example.com>, bob@example.com";
    let tool = |name, description, schema| ToolSpec {
        name,
        description,
        schema,
    };
    vec![
        tool(
            "list_mail",
            "Lists the newest mails of a mailbox with id, date, sender, subject and the first words. Use read_mail for their text.",
            object(
                json!({
                    "mailbox": { "type": "string", "enum": ["inbox", "sent", "starred", "trash", "spam"] },
                    "unread_only": { "type": "boolean" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": MAX_LISTED, "description": "20 if left out" },
                    "skip": { "type": "integer", "minimum": 0, "description": "How many of the newest to leave out, to list older ones" },
                    "account": text("Address of one account of the user, all if left out"),
                }),
                &["mailbox"],
            ),
        ),
        tool(
            "read_mail",
            "Reads the text of up to 10 mails. With whole_thread also all other mails of the same conversations.",
            object(json!({ "mails": mail_ids, "whole_thread": { "type": "boolean" } }), &["mails"]),
        ),
        tool(
            "show_mails",
            "Shows mails as cards the user can open. For answers that are a list of mails, instead of writing the list as text.",
            object(
                json!({ "mails": { "type": "array", "items": object(
                    json!({ "mail": text("Id like \"m3\""), "note": text("Why it is in the list, a few words") }),
                    &["mail", "note"],
                ) } }),
                &["mails"],
            ),
        ),
        tool(
            "suggest_directions",
            "Shows 2 to 4 different ways to go on, for example how to answer a mail, when it is not clear what the user wants. End your turn after it, they pick one or write something else.",
            object(
                json!({ "directions": { "type": "array", "items": object(
                    json!({ "title": text("A few words"), "detail": text("One short sentence") }),
                    &["title", "detail"],
                ) } }),
                &["directions"],
            ),
        ),
        tool(
            "read_draft",
            "Reads a draft of this chat as it is now, with the changes of the user.",
            object(json!({ "draft": text("Id like \"d1\"") }), &["draft"]),
        ),
        tool(
            "create_draft",
            "Writes a draft and shows it to the user as a card. Nothing is sent. A reply gets its recipients, subject and quote from the mail it answers, so leave those out.",
            object(
                json!({
                    "kind": { "type": "string", "enum": ["new", "reply", "reply_all", "forward"] },
                    "mail": text("Id of the mail to answer or forward, like \"m3\""),
                    "account": text("Address of the account a new mail is sent from"),
                    "to": text(addresses),
                    "cc": text(addresses),
                    "bcc": text(addresses),
                    "subject": text("Only for new mails"),
                    "body": text("Plain text without the quoted mail"),
                }),
                &["kind", "body"],
            ),
        ),
        tool(
            "edit_draft",
            "Changes a draft of this chat. Fields that are left out stay as they are, body replaces all of the text.",
            object(
                json!({
                    "draft": text("Id like \"d1\""),
                    "to": text(addresses),
                    "cc": text(addresses),
                    "bcc": text(addresses),
                    "subject": text(""),
                    "body": text("Plain text without the quoted mail"),
                }),
                &["draft"],
            ),
        ),
        tool(
            "mark_read",
            "Marks mails as read or unread. Only when the user asks for it.",
            object(json!({ "mails": mail_ids, "read": { "type": "boolean" } }), &["mails", "read"]),
        ),
        tool(
            "send_draft",
            "Sends a draft of this chat. The user is shown the whole mail and has to agree first. Only when they ask to send it.",
            object(json!({ "draft": text("Id like \"d1\"") }), &["draft"]),
        ),
    ]
}

impl Action {
    pub fn parse(name: &str, input: &str) -> Result<Self> {
        fn read<T: serde::de::DeserializeOwned>(input: &str) -> Result<T> {
            // only what is wrong and where, the input itself is known to the model
            serde_json::from_str(input).map_err(|e| format!("The input is not valid: {e}"))
        }
        Ok(match name {
            "list_mail" => Self::ListMail(read(input)?),
            "read_mail" => Self::ReadMail(read(input)?),
            "show_mails" => Self::ShowMails(read(input)?),
            "suggest_directions" => Self::SuggestDirections(read(input)?),
            "read_draft" => Self::ReadDraft(read(input)?),
            "create_draft" => Self::CreateDraft(read(input)?),
            "edit_draft" => Self::EditDraft(read(input)?),
            "mark_read" => Self::MarkRead(read(input)?),
            "send_draft" => Self::SendDraft(read(input)?),
            _ => return Err("There is no such tool.".into()),
        })
    }

    // no wildcard, a new tool has to say what it does
    pub fn access(&self) -> Access {
        match self {
            Self::ListMail(_)
            | Self::ReadMail(_)
            | Self::ShowMails(_)
            | Self::SuggestDirections(_)
            | Self::ReadDraft(_) => Access::Read,
            Self::CreateDraft(_) | Self::EditDraft(_) => Access::Draft,
            Self::MarkRead(_) => Access::Change,
            Self::SendDraft(_) => Access::Send,
        }
    }

    /// Mails that would be changed
    pub fn targets(&self) -> Vec<u32> {
        match self {
            Self::MarkRead(it) => it.mails.iter().map(|it| it.0).collect(),
            Self::ListMail(_)
            | Self::ReadMail(_)
            | Self::ShowMails(_)
            | Self::SuggestDirections(_)
            | Self::ReadDraft(_)
            | Self::CreateDraft(_)
            | Self::EditDraft(_)
            | Self::SendDraft(_) => vec![],
        }
    }

    pub fn options(&self) -> Value {
        match self {
            Self::MarkRead(it) => json!({ "read": it.read }),
            Self::ListMail(_)
            | Self::ReadMail(_)
            | Self::ShowMails(_)
            | Self::SuggestDirections(_)
            | Self::ReadDraft(_)
            | Self::CreateDraft(_)
            | Self::EditDraft(_)
            | Self::SendDraft(_) => json!({}),
        }
    }
}

/// Text for the model and what the user sees
#[derive(Debug)]
pub struct Outcome {
    pub output: String,
    pub view: Option<View>,
}

/// The tools of one chat
pub struct Tools<'a> {
    pub chat: &'a str,
    pub store: &'a Store,
    pub mailbox: &'a dyn Mailbox,
}

fn failed(e: impl Into<AiError>) -> String {
    let e: AiError = e.into();
    format!("{e}.")
}

impl Tools<'_> {
    /// What the user has to see before they can agree to a call
    pub async fn preview(&self, action: &Action) -> Result<Option<View>> {
        Ok(match action {
            Action::SendDraft(it) => {
                let draft = self.draft(it.draft).await?.0;
                if [&draft.fields.to, &draft.fields.cc, &draft.fields.bcc]
                    .iter()
                    .all(|it| it.trim().is_empty())
                {
                    return Err("The draft has no recipient.".into());
                }
                let accounts = self.store.accounts().await.map_err(failed)?;
                let from = accounts
                    .into_iter()
                    .find(|(id, _)| id.to_string() == draft.account_id);
                Some(View::Send {
                    from: from.map(|(_, address)| address).unwrap_or_default(),
                    draft_id: draft.id,
                    fields: draft.fields,
                })
            }
            Action::MarkRead(it) => {
                self.to_mark(it).await?;
                Some(View::MarkRead {
                    mails: action.targets(),
                    read: it.read,
                })
            }
            Action::ListMail(_)
            | Action::ReadMail(_)
            | Action::ShowMails(_)
            | Action::SuggestDirections(_)
            | Action::ReadDraft(_)
            | Action::CreateDraft(_)
            | Action::EditDraft(_) => None,
        })
    }

    /// `approved` is what the user saw when they agreed
    pub async fn run(&self, action: &Action, approved: Option<&View>) -> Result<Outcome> {
        match action {
            Action::ListMail(it) => self.list_mail(it).await,
            Action::ReadMail(it) => self.read_mail(it).await,
            Action::ShowMails(it) => self.show_mails(it).await,
            Action::SuggestDirections(it) => suggest(it),
            Action::ReadDraft(it) => {
                let (draft, _) = self.draft(it.draft).await?;
                Ok(Outcome {
                    output: describe(it.draft.0, &draft),
                    view: None,
                })
            }
            Action::CreateDraft(it) => self.create_draft(it).await,
            Action::EditDraft(it) => self.edit_draft(it).await,
            Action::MarkRead(it) => self.mark_read(it).await,
            Action::SendDraft(it) => self.send_draft(it, approved).await,
        }
    }

    async fn mails(&self, ids: &[MailId]) -> Result<Vec<MailRef>> {
        let known = self.store.mails(self.chat).await.map_err(failed)?;
        ids.iter()
            .map(|id| {
                let found = known.iter().find(|it| it.n == id.0).cloned();
                found.ok_or_else(|| format!("There is no mail m{} in this chat.", id.0))
            })
            .collect()
    }

    async fn to_mark(&self, it: &MarkRead) -> Result<Vec<MailRef>> {
        if it.mails.is_empty() || it.mails.len() > MAX_MARKED {
            return Err(format!("Mark 1 to {MAX_MARKED} mails at once."));
        }
        self.mails(&it.mails).await
    }

    /// One request per account. If only some of them work, the view has just the mails that changed.
    async fn mark_read(&self, it: &MarkRead) -> Result<Outcome> {
        let mut accounts = BTreeMap::<i64, Vec<MailRef>>::new();
        for mail in self.to_mark(it).await? {
            let account = mail
                .account_id
                .parse()
                .map_err(|_| "The account is gone.")?;
            accounts.entry(account).or_default().push(mail);
        }

        let (mut marked, mut problems) = (Vec::new(), Vec::new());
        for (account, mails) in accounts {
            let ids: Vec<_> = mails.iter().map(|it| it.message_id.clone()).collect();
            let numbers = mails.iter().map(|it| it.n);
            match self.mailbox.set_read(account, &ids, it.read).await {
                Ok(()) => marked.extend(numbers),
                // the answer can get lost after Gmail did it
                Err(e) => problems.push(format!("Not confirmed for {}: {e}.", names(numbers))),
            }
        }
        if marked.is_empty() {
            return Err(problems.join(" "));
        }
        let done = match problems.is_empty() {
            true => "Done.".into(),
            false => format!("Only done for {}.", names(marked.iter().copied())),
        };
        Ok(Outcome {
            output: std::iter::once(done)
                .chain(problems)
                .collect::<Vec<_>>()
                .join(" "),
            view: Some(View::MarkRead {
                mails: marked,
                read: it.read,
            }),
        })
    }

    /// With its fields as the model left them
    async fn draft(&self, id: DraftId) -> Result<(Draft, DraftFields)> {
        let known = self.store.draft(self.chat, id.0).await.map_err(failed)?;
        let known = known.ok_or_else(|| format!("There is no draft d{} in this chat.", id.0))?;
        let drafts = drafts::store::Store(self.store.0.clone());
        let draft = drafts
            .get(&known.draft_id)
            .await
            .map_err(|e| e.to_string())?;
        Ok((draft, known.written))
    }

    async fn account(&self, address: Option<&str>) -> Result<Vec<(i64, String)>> {
        let mut accounts = self.store.accounts().await.map_err(failed)?;
        if let Some(address) = address {
            accounts.retain(|(_, it)| it.eq_ignore_ascii_case(address.trim()));
        }
        match accounts.is_empty() {
            true => Err("The user has no such account.".into()),
            false => Ok(accounts),
        }
    }

    async fn list_mail(&self, it: &ListMail) -> Result<Outcome> {
        let accounts = self.account(it.account.as_deref()).await?;
        let limit = it.limit.unwrap_or(20).clamp(1, MAX_LISTED);
        let skip = it.skip.min(MAX_PAGES as usize * 100);
        let mut found = Vec::new();
        for (id, _) in &accounts {
            let mails = self
                .newest(*id, it, skip + limit)
                .await
                .map_err(|e| e.to_string())?;
            found.extend(mails.into_iter().map(|mail| (*id, mail)));
        }
        found.sort_by_key(|(_, mail)| std::cmp::Reverse(mail.internal_date));
        let found: Vec<_> = found.into_iter().skip(skip).take(limit).collect();

        let refs = self
            .store
            .number_mails(self.chat, &found, false)
            .await
            .map_err(failed)?;
        // the separator must not be part of a column
        let column = |text: &Option<String>, max| {
            line(text.as_ref().map(|it| it.replace('|', " ")).as_deref(), max)
        };
        let lines: Vec<_> = refs
            .iter()
            .zip(&found)
            .map(|(mail, (account, it))| {
                let account = accounts
                    .iter()
                    .find(|(id, _)| id == account && accounts.len() > 1);
                let unread = it.label_ids.iter().any(|it| it == "UNREAD");
                [
                    format!("m{}", mail.n),
                    date(it.internal_date),
                    column(&it.from_addr, 80),
                    column(&it.subject, 160),
                    if unread {
                        "unread".into()
                    } else {
                        "read".into()
                    },
                    account
                        .map(|(_, address)| format!("in {address}"))
                        .unwrap_or_default(),
                    column(&it.snippet, 120),
                ]
                .into_iter()
                .filter(|it| !it.is_empty())
                .collect::<Vec<_>>()
                .join(" | ")
            })
            .collect();
        let mailbox = format!("{:?}", it.mailbox);
        Ok(Outcome {
            output: match lines.is_empty() {
                true => "No mails.".into(),
                false => lines.join("\n"),
            },
            view: Some(View::Listed {
                mailbox,
                count: refs.len() as u32,
            }),
        })
    }

    async fn newest(
        &self,
        account: i64,
        it: &ListMail,
        wanted: usize,
    ) -> std::result::Result<Vec<Message>, AppError> {
        let repo = GmailRepo::new(self.store.0.clone(), account);
        let mut found = Vec::new();
        for page in 0..MAX_PAGES {
            let mailbox = match it.mailbox {
                MailboxName::Inbox => MailBox::Inbox,
                MailboxName::Sent => MailBox::Sent,
                MailboxName::Starred => MailBox::Starred,
                MailboxName::Trash => MailBox::Trash,
                MailboxName::Spam => MailBox::Spam,
            };
            let listed = repo.list_messages(mailbox, page).await?;
            let unread = |mail: &Message| mail.label_ids.iter().any(|it| it == "UNREAD");
            // a mail without a date is not loaded yet
            let mails = listed
                .messages
                .into_iter()
                .filter(|mail| mail.internal_date.is_some());
            found.extend(mails.filter(|mail| !it.unread_only || unread(mail)));
            if found.len() >= wanted || listed.next_page_param.is_none() {
                break;
            }
        }
        Ok(found)
    }

    async fn read_mail(&self, it: &ReadMail) -> Result<Outcome> {
        if it.mails.is_empty() || it.mails.len() > MAX_MAILS {
            return Err(format!("Read 1 to {MAX_MAILS} mails at once."));
        }
        let mut wanted: Vec<(i64, String)> = Vec::new();
        for mail in self.mails(&it.mails).await? {
            let account = mail
                .account_id
                .parse()
                .map_err(|_| "The account is gone.")?;
            let ids = match it.whole_thread {
                true => self
                    .store
                    .thread(account, &mail.message_id)
                    .await
                    .map_err(failed)?,
                false => vec![],
            };
            // a mail without a thread is not found there
            let ids = if ids.is_empty() {
                vec![mail.message_id]
            } else {
                ids
            };
            for id in ids {
                if !wanted.contains(&(account, id.clone())) {
                    wanted.push((account, id));
                }
            }
        }

        let mut mails = Vec::new();
        for (account, id) in wanted {
            let repo = GmailRepo::new(self.store.0.clone(), account);
            let mail = repo
                .get_message(&id)
                .await
                .map_err(|_| "A mail does not exist anymore.")?;
            mails.push((account, mail));
        }
        let refs = self
            .store
            .number_mails(self.chat, &mails, true)
            .await
            .map_err(failed)?;
        let mut output = String::new();
        for (mail, (_, it)) in refs.iter().zip(&mails) {
            let room = MAX_READ
                .saturating_sub(output.chars().count())
                .min(MAX_MAIL);
            output.push_str(&document(mail.n, it, room));
        }
        Ok(Outcome {
            output,
            view: Some(View::Read {
                mails: refs.iter().map(|it| it.n).collect(),
            }),
        })
    }

    async fn show_mails(&self, it: &ShowMails) -> Result<Outcome> {
        let ids: Vec<_> = it.mails.iter().map(|it| it.mail).collect();
        if ids.is_empty() || ids.len() > MAX_LISTED {
            return Err(format!("Show 1 to {MAX_LISTED} mails."));
        }
        self.mails(&ids).await?;
        let cards = it.mails.iter().map(|it| MailCard {
            n: it.mail.0,
            note: line(Some(&it.note), 160),
        });
        Ok(Outcome {
            output: "Shown to the user. Do not repeat the list.".into(),
            view: Some(View::Mails {
                cards: cards.collect(),
            }),
        })
    }

    async fn create_draft(&self, it: &CreateDraft) -> Result<Outcome> {
        let mode = match it.kind {
            DraftKind::New => ComposeMode::New,
            DraftKind::Reply => ComposeMode::Reply,
            DraftKind::ReplyAll => ComposeMode::ReplyAll,
            DraftKind::Forward => ComposeMode::Forward,
        };
        let source = match (it.kind, it.mail) {
            (DraftKind::New, _) => None,
            (_, Some(mail)) => self.mails(&[mail]).await?.pop(),
            (_, None) => return Err("Say which mail with \"mail\".".into()),
        };
        let account = match &source {
            Some(mail) => mail
                .account_id
                .parse()
                .map_err(|_| "The account is gone.")?,
            None => match self.account(it.account.as_deref()).await?.as_slice() {
                [(id, _)] => *id,
                _ => {
                    return Err(
                        "The user has several accounts, say which one with \"account\".".into(),
                    )
                }
            },
        };
        // before anything is created
        check(&it.text)?;
        let source_id = source.as_ref().map(|it| it.message_id.clone());
        let draft = self
            .mailbox
            .create_draft(account, mode, source_id)
            .await
            .map_err(|e| e.to_string())?;
        let fields = it.text.apply(&draft.fields);
        let draft = self
            .mailbox
            .save_draft(&draft, fields)
            .await
            .map_err(|e| e.to_string())?;
        let n = self
            .store
            .number_draft(self.chat, &draft.id, &draft.fields)
            .await
            .map_err(failed)?;
        Ok(Outcome {
            output: format!(
                "Created and shown to the user, not sent.\n{}",
                describe(n, &draft)
            ),
            view: Some(View::Draft {
                account_id: draft.account_id,
                draft_id: draft.id,
            }),
        })
    }

    async fn edit_draft(&self, it: &EditDraft) -> Result<Outcome> {
        check(&it.text)?;
        let (draft, written) = self.draft(it.draft).await?;
        if !draft.editable() {
            return Err("The draft cannot be changed anymore.".into());
        }
        let fields = it.text.apply(&draft.fields);
        if !same(&draft.fields, &written) {
            return Ok(Outcome {
                output: "The user changed this draft themselves. Your version is shown next to theirs and they decide, so do not repeat it.".into(),
                view: Some(View::Proposal {
                    account_id: draft.account_id,
                    draft_id: draft.id,
                    fields,
                    accepted: None,
                }),
            });
        }
        let draft = self
            .mailbox
            .save_draft(&draft, fields)
            .await
            .map_err(|e| e.to_string())?;
        self.store
            .number_draft(self.chat, &draft.id, &draft.fields)
            .await
            .map_err(failed)?;
        Ok(Outcome {
            output: format!("Changed.\n{}", describe(it.draft.0, &draft)),
            view: Some(View::Draft {
                account_id: draft.account_id,
                draft_id: draft.id,
            }),
        })
    }

    /// The user takes the version of the model over their own
    pub async fn accept(
        &self,
        draft_id: &str,
        fields: &DraftFields,
    ) -> std::result::Result<(), AppError> {
        let draft = drafts::store::Store(self.store.0.clone())
            .get(draft_id)
            .await?;
        // the quote is not the model's to change
        let fields = DraftFields {
            quote_html: draft.fields.quote_html.clone(),
            ..fields.clone()
        };
        let draft = self.mailbox.save_draft(&draft, fields).await?;
        if self
            .store
            .number_draft(self.chat, draft_id, &draft.fields)
            .await
            .is_err()
        {
            log::warn!("a taken draft counts as changed by the user");
        }
        Ok(())
    }

    async fn send_draft(&self, it: &OneDraft, approved: Option<&View>) -> Result<Outcome> {
        let (draft, _) = self.draft(it.draft).await?;
        let seen = match approved {
            Some(View::Send {
                draft_id, fields, ..
            }) => *draft_id == draft.id && *fields == draft.fields,
            _ => false,
        };
        if !seen {
            return Err(
                "The draft changed after the user agreed, so it was not sent. Ask again.".into(),
            );
        }
        self.mailbox
            .send_draft(&draft)
            .await
            .map_err(|e| e.to_string())?;
        Ok(Outcome {
            output: "Sent.".into(),
            view: approved.cloned(),
        })
    }
}

/// `m1, m2`
fn names(mails: impl Iterator<Item = u32>) -> String {
    mails
        .map(|n| format!("m{n}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn suggest(it: &SuggestDirections) -> Result<Outcome> {
    if !(2..=4).contains(&it.directions.len()) {
        return Err("Suggest 2 to 4 directions.".into());
    }
    let directions = it.directions.iter().map(|it| Direction {
        title: line(Some(&it.title), 60),
        detail: line(Some(&it.detail), 200),
    });
    Ok(Outcome {
        output: "Shown to the user. End your turn now without repeating them.".into(),
        view: Some(View::Directions {
            directions: directions.collect(),
        }),
    })
}

fn check(text: &DraftText) -> Result<()> {
    for addresses in [&text.to, &text.cc, &text.bcc].into_iter().flatten() {
        parse_addresses(addresses).map_err(|_| {
            format!(
                "Not a list of mail addresses: {}",
                line(Some(addresses), 200)
            )
        })?;
    }
    if text
        .subject
        .as_ref()
        .is_some_and(|it| it.contains(['\r', '\n', '\0']))
    {
        return Err("The subject has to be one line.".into());
    }
    Ok(())
}

/// The user agrees to what they see, so nothing else may be in there. Some scripts and emoji need
/// joiners and variants, but only one after a letter: a row of them can spell something.
fn visible(text: &str) -> String {
    let joins = |c| matches!(c, '\u{200c}' | '\u{200d}' | '\u{fe0e}' | '\u{fe0f}');
    let mut shown = String::with_capacity(text.len());
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        let last = shown.chars().next_back().unwrap_or(' ');
        let keep = match joins(c) {
            true if joins(last) => (last, c) == ('\u{fe0f}', '\u{200d}'),
            // the emoji of a key
            true if last.is_ascii() => c == '\u{fe0f}' && rest.peek() == Some(&'\u{20e3}'),
            true => !last.is_whitespace(),
            false => !is_invisible(c) && (!c.is_control() || matches!(c, '\n' | '\r' | '\t')),
        };
        if keep {
            shown.push(c);
        }
    }
    shown
}

impl DraftText {
    fn apply(&self, old: &DraftFields) -> DraftFields {
        let or = |new: &Option<String>, old: &String| match new {
            Some(new) => visible(new),
            None => old.clone(),
        };
        DraftFields {
            to: or(&self.to, &old.to),
            cc: or(&self.cc, &old.cc),
            bcc: or(&self.bcc, &old.bcc),
            subject: or(&self.subject, &old.subject),
            body_html: match &self.body {
                Some(body) => text_to_html(&visible(body)),
                None => old.body_html.clone(),
            },
            body_text: or(&self.body, &old.body_text),
            quote_html: old.quote_html.clone(),
        }
    }
}

/// Gmail changes line ends and html of a draft when it is uploaded, that is not the user
fn same(a: &DraftFields, b: &DraftFields) -> bool {
    let key = |it: &DraftFields| {
        let text = it.body_text.replace("\r\n", "\n").trim_end().to_owned();
        (
            it.to.clone(),
            it.cc.clone(),
            it.bcc.clone(),
            it.subject.clone(),
            text,
        )
    };
    key(a) == key(b)
}

fn describe(n: u32, draft: &Draft) -> String {
    let it = &draft.fields;
    let header = [
        ("to", &it.to),
        ("cc", &it.cc),
        ("bcc", &it.bcc),
        ("subject", &it.subject),
    ]
    .into_iter()
    .filter(|(_, value)| !value.trim().is_empty())
    .map(|(name, value)| format!("{name}: {}\n", line(Some(value), 500)))
    .collect::<String>();
    let status = format!("{:?}", draft.status).to_lowercase();
    let text = contain(&it.body_text);
    format!("<draft id=\"d{n}\" status=\"{status}\">\n{header}\n{text}\n</draft>\n")
}

fn document(n: u32, mail: &Message, room: usize) -> String {
    let body = |mime: &str| {
        let part = mail.contents.iter().find(|it| it.mime_type == mime);
        part.map(|it| it.body.clone())
    };
    let (text, shortened) = readable(&MailText {
        subject: mail.subject.clone(),
        from_addr: mail.from_addr.clone(),
        plain: body("text/plain"),
        html: body("text/html"),
    });
    let header = [
        ("from", &mail.from_addr),
        ("to", &mail.to_addrs),
        ("cc", &mail.cc_addrs),
        ("subject", &mail.subject),
    ]
    .into_iter()
    .filter_map(|(name, value)| {
        Some(format!(
            "{name}: {}\n",
            line(value.as_deref().filter(|it| !it.is_empty()), 500)
        ))
        .filter(|it| !it.ends_with(": \n"))
    })
    .collect::<String>();
    let mut shown = contain(&first_chars(&text, room));
    if text.chars().count() > room {
        shown.push_str("\n[The rest was cut, the mail is too long.]");
    }
    if shortened {
        shown.push_str("\n[Quotes earlier mails, use whole_thread to read those.]");
    }
    if text.is_empty() && !shortened {
        shown.push_str("[No text. It has only pictures or attachments, or was not loaded yet.]");
    }
    let date = date(mail.internal_date);
    format!("<mail id=\"m{n}\">\n{header}date: {date}\n\n{shown}\n</mail>\n")
}

/// A mail must not end its own tag and go on as if the app said it
pub fn contain(text: &str) -> String {
    // of any tag, models do not care how it is written
    text.replace("</", "< /")
}

fn date(millis: Option<i64>) -> String {
    millis
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|it| {
            it.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

/// Everything in one line
pub fn line(text: Option<&str>, max: usize) -> String {
    let text = visible(text.unwrap_or_default())
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    first_chars(&contain(&text), max)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The smallest input a schema allows
    fn example(schema: &Value) -> Value {
        if let Some(allowed) = schema["enum"].as_array() {
            return allowed[0].clone();
        }
        match schema["type"].as_str().unwrap() {
            "object" => schema["required"]
                .as_array()
                .unwrap()
                .iter()
                .map(|key| key.as_str().unwrap())
                .map(|key| (key.to_owned(), example(&schema["properties"][key])))
                .collect::<serde_json::Map<_, _>>()
                .into(),
            "array" => json!([example(&schema["items"])]),
            // also fine as an id
            "string" => json!("1"),
            "integer" => json!(1),
            "boolean" => json!(true),
            other => panic!("no example for {other}"),
        }
    }

    #[test]
    fn every_tool_takes_what_its_schema_says() {
        for spec in specs() {
            let mut all = spec.schema.clone();
            let keys = spec.schema["properties"].as_object().unwrap().keys();
            all["required"] = keys.cloned().collect();
            for schema in [&spec.schema, &all] {
                let input = example(schema).to_string();
                let parsed = Action::parse(spec.name, &input);
                assert!(parsed.is_ok(), "{} {input}: {parsed:?}", spec.name);
            }
            // what is required there is required here
            for key in spec.schema["required"].as_array().unwrap() {
                let mut input = example(&spec.schema);
                input.as_object_mut().unwrap().remove(key.as_str().unwrap());
                let parsed = Action::parse(spec.name, &input.to_string());
                // the draft is written without a text then, that is harmless
                let optional = spec.name == "create_draft" && key == "body";
                assert_eq!(parsed.is_err(), !optional, "{} without {key}", spec.name);
            }
        }
    }
}
