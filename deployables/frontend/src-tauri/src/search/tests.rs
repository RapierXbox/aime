//! The index and the search with a fake model on a real database

use std::{collections::VecDeque, sync::Arc, time::Duration};

use sqlx::sqlite::SqlitePoolOptions;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

use super::{index::Failures, store::MAX_TRIES, *};

/// One dimension per topic
const TOPICS: [&str; 3] = ["invoice", "holiday", "football"];

#[derive(Default)]
struct Model {
    name: Mutex<String>,
    /// texts of all successful calls
    embedded: Mutex<Vec<String>>,
    /// size of every call, failed ones too
    batches: Mutex<Vec<usize>>,
    /// answers of the next calls, `None` works
    answers: Mutex<VecDeque<Option<AimeError>>>,
    /// a text with this word fails every time
    poison: Option<&'static str>,
    /// more texts than this time out
    too_many: Option<usize>,
    rerank_fails: bool,
    /// the user turns the search off while the next call is on the way
    turns_off: Mutex<Option<DbPool>>,
}

impl Model {
    fn embedded(&self) -> usize {
        self.embedded.lock().unwrap().len()
    }
}

struct Fake(Arc<Model>);

#[async_trait]
impl Embedder for Fake {
    fn max_batch(&self) -> usize {
        4
    }

    async fn embed(&self, texts: &[String]) -> Result<Embeddings, AimeError> {
        let model = &self.0;
        model.batches.lock().unwrap().push(texts.len());
        let turns_off = model.turns_off.lock().unwrap().take();
        if let Some(db) = turns_off {
            Store(db).set_enabled(false).await?;
        }
        if let Some(Some(e)) = model.answers.lock().unwrap().pop_front() {
            return Err(e);
        }
        if model.too_many.is_some_and(|it| texts.len() > it) {
            return Err(AimeError::Server { status: 504 });
        }
        if let Some(poison) = model.poison {
            if texts.iter().any(|it| it.contains(poison)) {
                return Err(AimeError::Server { status: 500 });
            }
        }
        model.embedded.lock().unwrap().extend_from_slice(texts);
        Ok(Embeddings {
            model: model.name.lock().unwrap().clone(),
            dim: 3,
            vectors: texts
                .iter()
                .map(|text| {
                    TOPICS
                        .map(|topic| text.matches(topic).count() as f32)
                        .to_vec()
                })
                .collect(),
        })
    }
}

#[async_trait]
impl Reranker for Fake {
    /// prefers short mails
    async fn rerank(&self, _query: &str, docs: &[String]) -> Result<Vec<usize>, AimeError> {
        if self.0.rerank_fails {
            return Err(AimeError::Server { status: 504 });
        }
        let mut order: Vec<usize> = (0..docs.len()).collect();
        order.sort_by_key(|&i| docs[i].len());
        Ok(order)
    }
}

struct Setup {
    search: Arc<MailSearch>,
    model: Arc<Model>,
    db: DbPool,
    changes: UnboundedReceiver<SearchIndex>,
}

impl Setup {
    async fn new(model: Model) -> Self {
        // one connection, since each one to :memory: is its own database
        let db = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&db).await.unwrap();
        for sql in [
            "INSERT INTO email_accounts (id, email, account_name, account_config) VALUES (1, 'a@b.c', 'test', '{}')",
            "INSERT INTO labels (account_id, id, name, type) VALUES (1, 'INBOX', 'INBOX', 'system'), (1, 'TRASH', 'TRASH', 'system')",
        ] {
            sqlx::query(sql).execute(&db).await.unwrap();
        }
        let model = Arc::new(model);
        let (send, changes) = unbounded_channel();
        let search = MailSearch::new(
            db.clone(),
            Box::new(Fake(model.clone())),
            Box::new(Fake(model.clone())),
            Box::new(move |status| {
                let _ = send.send(status);
            }),
        );
        Self {
            search: Arc::new(search),
            model,
            db,
            changes,
        }
    }

    /// Higher `date` is newer
    async fn add(&self, id: &str, date: i64, body: &str) {
        sqlx::query("INSERT INTO messages (account_id, provider_msg_id, internal_date, subject) VALUES (1, ?, ?, 'mail')")
            .bind(id).bind(date).execute(&self.db).await.unwrap();
        sqlx::query("INSERT INTO message_contents (account_id, provider_msg_id, mime_type, body) VALUES (1, ?, 'text/plain', ?)")
            .bind(id).bind(body).execute(&self.db).await.unwrap();
        self.label(id, "INBOX").await;
    }

    async fn label(&self, id: &str, label: &str) {
        sqlx::query("INSERT INTO message_has_label (account_id, provider_msg_id, label_id) VALUES (1, ?, ?)")
            .bind(id).bind(label).execute(&self.db).await.unwrap();
    }

    async fn sql(&self, sql: &'static str) {
        sqlx::query(sql).execute(&self.db).await.unwrap();
    }

    fn start(&self) {
        let search = self.search.clone();
        tokio::spawn(async move { search.run().await });
    }

    async fn until(&mut self, done: impl Fn(&SearchIndex) -> bool) -> SearchIndex {
        let wait = async {
            loop {
                let status = self.changes.recv().await.unwrap();
                if done(&status) {
                    return status;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(10), wait)
            .await
            .expect("status did not come")
    }

    async fn index(&self) {
        self.search.store.set_enabled(true).await.unwrap();
        self.search.index_pending(&mut Failures::default()).await.unwrap();
    }

    async fn find(&self, query: &str) -> Vec<String> {
        let hits = self.search.search(query).await.unwrap();
        hits.into_iter()
            .map(|it| it.message.provider_msg_id.unwrap())
            .collect()
    }
}

#[tokio::test]
async fn nothing_is_sent_before_the_user_turns_it_on() {
    let mut it = Setup::new(Model::default()).await;
    it.add("a", 1, "invoice").await;
    it.start();
    let status = it.until(|it| it.total == 1).await;
    assert_eq!((status.enabled, status.indexed), (false, 0));
    it.search.mail_changed();
    assert_eq!(
        it.search.search("invoice").await.unwrap_err(),
        AimeError::SearchOff
    );
    assert!(it.model.batches.lock().unwrap().is_empty());

    it.search.set_enabled(true).await.unwrap();
    it.until(|it| it.indexed == 1 && it.state == SearchIndexState::Idle)
        .await;
    assert_eq!(*it.model.embedded.lock().unwrap(), ["mail\ninvoice"]);

    it.search.set_enabled(false).await.unwrap();
    it.add("b", 2, "football").await;
    it.search.mail_changed();
    it.until(|it| it.total == 2).await;
    assert_eq!(it.model.embedded(), 1);
}

#[tokio::test]
async fn goes_on_where_the_credits_ran_out() {
    let model = Model {
        answers: Mutex::new([None, Some(AimeError::OutOfCredits)].into()),
        ..Default::default()
    };
    let mut it = Setup::new(model).await;
    for i in 0..10 {
        it.add(&i.to_string(), i, "invoice").await;
    }
    it.search.set_enabled(true).await.unwrap();
    it.start();
    let stopped = SearchIndexState::Stopped {
        error: AimeError::OutOfCredits,
        retry_in_secs: None,
    };
    let status = it.until(|it| it.state == stopped).await;
    assert_eq!((status.indexed, status.total), (4, 10));

    // a sync does not send mail to a server that refuses it anyway
    it.search.mail_changed();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(it.model.batches.lock().unwrap().len(), 2);

    it.search.resume();
    it.until(|it| it.indexed == 10 && it.state == SearchIndexState::Idle)
        .await;
    assert_eq!(it.model.embedded(), 10, "nothing is paid twice");
}

#[tokio::test]
async fn waits_as_long_as_the_server_asks() {
    let limited = AimeError::RateLimited {
        retry_after_secs: 1,
    };
    let model = Model {
        answers: Mutex::new([Some(limited.clone())].into()),
        ..Default::default()
    };
    let mut it = Setup::new(model).await;
    it.add("a", 1, "invoice").await;
    it.start();
    it.search.set_enabled(true).await.unwrap();
    it.until(|it| {
        it.state
            == SearchIndexState::Stopped {
                error: limited.clone(),
                retry_in_secs: Some(1),
            }
    })
    .await;
    it.until(|it| it.indexed == 1).await;
}

#[tokio::test]
async fn one_bad_mail_does_not_stop_the_others() {
    let model = Model {
        poison: Some("poison"),
        ..Default::default()
    };
    let it = Setup::new(model).await;
    for i in 0..9 {
        it.add(&i.to_string(), i, if i == 5 { "poison" } else { "invoice" })
            .await;
    }
    it.index().await;
    let status = it.search.status();
    assert_eq!((status.indexed, status.total), (8, 9));
    assert_eq!(status.state, SearchIndexState::Idle);

    // every try costs credits, so it is given up at some point
    let calls = || it.model.batches.lock().unwrap().len();
    for _ in 1..MAX_TRIES {
        let before = calls();
        it.index().await;
        assert_eq!(calls(), before + 2, "the mail and another text");
    }
    let before = calls();
    it.index().await;
    assert_eq!(calls(), before);
    let status = it.search.status();
    assert_eq!((status.indexed, status.total), (8, 9));
    assert_eq!(it.find("invoice").await.len(), 8);

    // another model may be able to handle it
    *it.model.name.lock().unwrap() = "new".into();
    it.find("invoice").await;
    let before = calls();
    it.index().await;
    assert!(calls() > before + 2);
    assert_eq!(it.search.status().indexed, 8);

    // and so may be another text
    it.sql("UPDATE message_contents SET body = 'invoice' WHERE body = 'poison'")
        .await;
    it.index().await;
    assert_eq!(it.search.status().indexed, 9);
}

#[tokio::test]
async fn answers_that_make_no_sense_are_not_paid_forever() {
    let mut failures = Failures::default();
    let mut pause = |e| failures.retry_in_secs(&e);
    assert_eq!(pause(AimeError::Unreachable), Some(15));
    assert_eq!(pause(AimeError::BadResponse), Some(30));
    assert_eq!(pause(AimeError::BadResponse), Some(60));
    assert_eq!(pause(AimeError::BadResponse), None);
    assert_eq!(pause(AimeError::BadResponse), None, "one try per click");

    // a batch that works starts over
    let it = Setup::new(Model::default()).await;
    it.add("a", 1, "invoice").await;
    it.search.store.set_enabled(true).await.unwrap();
    it.search.index_pending(&mut failures).await.unwrap();
    assert_eq!(
        failures.retry_in_secs(&AimeError::BadResponse),
        Some(15)
    );
}

#[tokio::test]
async fn a_broken_server_is_not_taken_for_a_bad_mail() {
    let failure = || Some(AimeError::Server { status: 500 });
    let model = Model {
        answers: Mutex::new((0..10).map(|_| failure()).collect()),
        ..Default::default()
    };
    let it = Setup::new(model).await;
    for i in 0..4 {
        it.add(&i.to_string(), i, "invoice").await;
    }
    it.search.store.set_enabled(true).await.unwrap();
    let result = it.search.index_pending(&mut Failures::default()).await;
    assert_eq!(result, Err(AimeError::Server { status: 500 }));
    // 4, 2, 1 and the check with another text
    assert_eq!(*it.model.batches.lock().unwrap(), [4, 2, 1, 1]);
}

#[tokio::test]
async fn a_slow_server_gets_smaller_batches() {
    let model = Model {
        too_many: Some(2),
        ..Default::default()
    };
    let it = Setup::new(model).await;
    for i in 0..8 {
        it.add(&i.to_string(), i, "invoice").await;
    }
    it.index().await;
    assert_eq!(*it.model.batches.lock().unwrap(), [4, 2, 2, 2, 2]);
}

#[tokio::test]
async fn the_index_follows_the_mail() {
    let it = Setup::new(Model::default()).await;
    it.add("a", 1, "invoice").await;
    it.add("b", 2, "holiday").await;
    it.sql("INSERT INTO messages (account_id, provider_msg_id) VALUES (1, 'skeleton')")
        .await;
    it.index().await;
    assert_eq!(it.model.embedded(), 2);

    it.sql("DELETE FROM messages WHERE provider_msg_id = 'a'")
        .await;
    assert_eq!(it.search.store.count().await.unwrap(), (1, 1));

    // the same text again changes nothing, another one does
    it.sql("UPDATE message_contents SET body = 'holiday'").await;
    it.index().await;
    assert_eq!(it.model.embedded(), 2);
    it.sql("UPDATE message_contents SET body = 'football'")
        .await;
    it.index().await;
    assert_eq!(it.model.embedded.lock().unwrap()[2..], ["mail\nfootball"]);
    assert_eq!(it.find("football").await, ["b"]);
}

#[tokio::test]
async fn a_new_model_replaces_all_vectors() {
    let mut it = Setup::new(Model::default()).await;
    it.add("a", 1, "invoice").await;
    it.add("b", 2, "holiday").await;
    it.index().await;

    *it.model.name.lock().unwrap() = "new".into();
    assert!(it.find("invoice").await.is_empty());
    while it.changes.try_recv().is_ok() {}
    it.start();
    it.until(|it| it.indexed == 0).await;
    it.until(|it| it.indexed == 2 && it.state == SearchIndexState::Idle)
        .await;
    assert_eq!(it.find("invoice").await.len(), 2);
}

#[tokio::test]
async fn mail_without_text_is_done_without_a_vector() {
    let it = Setup::new(Model::default()).await;
    it.sql(
        "INSERT INTO messages (account_id, provider_msg_id, internal_date) VALUES (1, 'empty', 1)",
    )
    .await;
    it.index().await;
    assert_eq!(it.search.status().indexed, 1);
    assert_eq!(it.model.embedded(), 0);
    assert!(it.find("invoice").await.is_empty());
}

#[tokio::test]
async fn results_are_the_closest_mails_in_the_order_of_the_reranker() {
    let mut it = Setup::new(Model::default()).await;
    for i in 0..RESULTS as i64 {
        it.add(&format!("other{i}"), i, "football").await;
    }
    it.add("long", 100, "invoice for the new roof").await;
    it.add("short", 101, "invoice").await;
    it.add("trash", 102, "invoice").await;
    it.index().await;
    it.label("trash", "TRASH").await;

    let found = it.find("invoice").await;
    assert_eq!(found.len(), RESULTS);
    assert!(found.contains(&"long".into()) && found.contains(&"short".into()));
    assert!(!found.contains(&"trash".into()));
    assert!(it.find("  ").await.is_empty());

    // without the reranker the similarity has to do
    let model = Model {
        rerank_fails: true,
        ..Default::default()
    };
    it = Setup::new(model).await;
    it.add("a", 1, "football").await;
    it.add("b", 2, "invoice").await;
    it.index().await;
    assert_eq!(it.find("invoice").await, ["b", "a"]);
}

#[tokio::test]
async fn nothing_is_sent_after_the_user_turns_it_off() {
    let it = Setup::new(Model::default()).await;
    for i in 0..10 {
        it.add(&i.to_string(), i, "invoice").await;
    }
    *it.model.turns_off.lock().unwrap() = Some(it.db.clone());
    it.index().await;
    assert_eq!(*it.model.batches.lock().unwrap(), [4]);
    assert_eq!(it.search.status().state, SearchIndexState::Idle);
}

#[tokio::test]
async fn a_logout_turns_the_search_off() {
    let it = Setup::new(Model::default()).await;
    it.add("a", 1, "invoice").await;
    it.index().await;
    let logged_out = AimeAuth::LoggedOut {
        device_removed: false,
    };
    it.search.auth_changed(logged_out).await;
    it.search
        .auth_changed(AimeAuth::LoggedIn { email: None })
        .await;
    assert!(!it.search.store.enabled().await.unwrap());
    assert!(!it.search.status().enabled);
}

#[tokio::test]
async fn a_batch_that_waits_for_its_turn_is_dropped_when_turned_off() {
    let it = Setup::new(Model::default()).await;
    it.add("a", 1, "invoice").await;
    it.search.store.set_enabled(true).await.unwrap();
    let turn = it.search.turn.lock().await;
    let search = it.search.clone();
    let indexer = tokio::spawn(async move { search.index_pending(&mut Failures::default()).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    it.search.set_enabled(false).await.unwrap();
    drop(turn);
    indexer.await.unwrap().unwrap();
    assert!(it.model.batches.lock().unwrap().is_empty());
}
