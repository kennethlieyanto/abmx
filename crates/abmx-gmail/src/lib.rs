//! Gmail as a [`abmx_core::Fetcher`].
//!
//! Routing is label-driven: the user applies one `receipt/<id>` label to a message,
//! and the configured `[labels]` table chooses the parser and ledger account.
//! The fetcher never guesses from sender or subject.

pub mod auth;
pub mod client;
pub mod sample;

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use abmx_core::{FetchBatch, FetchRequest, Fetcher, MessageKey, RawMessage};
use chrono::{Duration, NaiveDate};

pub use auth::{
    authorize, authorize_auto, authorize_manual, revoke_refresh_token, Credentials, OAuthConfig,
    TokenStore, REVOKE_URL,
};
pub use client::{GmailClient, GmailError, GmailLabel, MessageMeta, Profile};
pub use sample::SampleMessage;

pub const DEFAULT_BASE_URL: &str = "https://gmail.googleapis.com/gmail/v1";
pub const DEFAULT_USER: &str = "me";

/// How far back a sync should look.
///
/// An absolute date is useful for a one-off backfill. A relative age is
/// evaluated by Gmail on every run, so the window stays bounded as the mailbox
/// grows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Since {
    Date(NaiveDate),
    Age { count: u64, unit: AgeUnit },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgeUnit {
    Days,
    Weeks,
    Months,
    Years,
}

impl AgeUnit {
    fn suffix(self) -> &'static str {
        match self {
            Self::Days => "d",
            Self::Weeks => "w",
            Self::Months => "m",
            Self::Years => "y",
        }
    }
}

impl Since {
    /// The Gmail search term that implements this window.
    pub fn query_term(self) -> String {
        match self {
            Self::Date(date) => {
                // Gmail's `after:` is exclusive; subtract a day so the date
                // the user typed is included.
                let after = date - Duration::days(1);
                format!("after:{}", after.format("%Y/%m/%d"))
            }
            Self::Age { count, unit } => match unit {
                AgeUnit::Weeks => format!("newer_than:{}d", count.saturating_mul(7)),
                AgeUnit::Days | AgeUnit::Months | AgeUnit::Years => {
                    format!("newer_than:{count}{}", unit.suffix())
                }
            },
        }
    }
}

impl fmt::Display for Since {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Date(date) => write!(formatter, "{date}"),
            Self::Age { count, unit } => write!(formatter, "{count}{}", unit.suffix()),
        }
    }
}

impl FromStr for Since {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let text = text.trim();
        if let Ok(date) = NaiveDate::parse_from_str(text, "%Y-%m-%d") {
            return Ok(Self::Date(date));
        }

        // `-30d` reads naturally as "30 days ago"; `since` already implies the
        // direction, so the sign is accepted and normalised away.
        let text = text.strip_prefix('-').unwrap_or(text);
        let mut characters = text.chars();
        let unit = characters
            .next_back()
            .ok_or_else(|| "a history window cannot be empty".to_owned())?;
        let number = characters.as_str();
        if number.is_empty() {
            return Err(format!(
                "`{text}` is not a history window; use a date like 2026-11-10 or a window like 30d"
            ));
        }

        let count: u64 = number.parse().map_err(|_| {
            format!(
                "`{text}` is not a history window; use a date like 2026-11-10 or a window like 30d"
            )
        })?;
        if count == 0 {
            return Err("a history window must be longer than zero".to_owned());
        }

        let unit = match unit.to_ascii_lowercase() {
            'd' => AgeUnit::Days,
            'w' => AgeUnit::Weeks,
            'm' => AgeUnit::Months,
            'y' => AgeUnit::Years,
            other => {
                return Err(format!(
                    "unknown history window unit `{other}`; use d, w, m, or y"
                ));
            }
        };

        Ok(Self::Age { count, unit })
    }
}

/// Everything the fetcher needs. Built from `abmx.toml` by the CLI.
#[derive(Debug, Clone)]
pub struct GmailConfig {
    /// Gmail user id; `me` means "the authenticated account".
    pub user: String,
    pub base_url: String,
    pub token_url: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub token_path: PathBuf,
    /// Labels under this prefix belong to abmx; the remainder is the parser id.
    pub prefix: String,
    /// Ignore mail outside this history window.
    pub since: Option<Since>,
    /// Hard cap. Exceeding it is an error, never a silent truncation.
    pub max_messages: usize,
}

impl GmailConfig {
    pub fn new(client_id: impl Into<String>, token_path: impl Into<PathBuf>) -> Self {
        Self {
            user: DEFAULT_USER.to_owned(),
            base_url: DEFAULT_BASE_URL.to_owned(),
            token_url: auth::TOKEN_URL.to_owned(),
            client_id: client_id.into(),
            client_secret: None,
            token_path: token_path.into(),
            prefix: "receipt/".to_owned(),
            since: None,
            max_messages: 10_000,
        }
    }
}

pub struct GmailFetcher {
    client: GmailClient,
    prefix: String,
    since: Option<Since>,
    max_messages: usize,
}

impl GmailFetcher {
    pub fn new(config: GmailConfig) -> Result<Self, GmailError> {
        let store = TokenStore::new(config.token_path.clone());
        let credentials = store.load()?.ok_or(GmailError::NotAuthorized)?;

        let client = GmailClient::new(client::GmailClientConfig {
            user: config.user,
            base_url: config.base_url,
            token_url: config.token_url,
            client_id: config.client_id,
            client_secret: config.client_secret,
            store,
            credentials,
        });

        Ok(Self {
            client,
            prefix: config.prefix,
            since: config.since,
            max_messages: config.max_messages.max(1),
        })
    }

    pub fn client(&self) -> &GmailClient {
        &self.client
    }

    /// Every Gmail label.
    pub fn labels(&self) -> Result<Vec<GmailLabel>, GmailError> {
        self.client.list_labels()
    }

    /// Every label under the configured prefix, sorted by name.
    ///
    /// The prefix is matched case-insensitively: Gmail preserves the case the
    /// user typed, and `Receipt/` vs `receipt/` must not split the corpus.
    pub fn routed_labels(&self) -> Result<Vec<GmailLabel>, GmailError> {
        let prefix = self.prefix.to_ascii_lowercase();
        let mut labels: Vec<GmailLabel> = self
            .client
            .list_labels()?
            .into_iter()
            .filter(|label| label.name.to_ascii_lowercase().starts_with(&prefix))
            .collect();
        labels.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(labels)
    }

    /// Every message id carrying a label id, fully paginated.
    pub fn message_ids(&self, label_id: &str) -> Result<Vec<String>, GmailError> {
        let mut query = "-in:spam -in:trash".to_owned();
        if let Some(since) = self.since {
            query.push(' ');
            query.push_str(&since.query_term());
        }

        let mut ids = Vec::new();
        let mut page_token = None;
        loop {
            let page = self.client.list_messages(
                &query,
                &[label_id.to_owned()],
                page_token.as_deref(),
                500,
            )?;
            ids.extend(page.ids);
            page_token = page.next_page_token;
            if page_token.is_none() {
                break;
            }
        }
        Ok(ids)
    }

    /// Full RFC 5322 bytes.
    pub fn raw(&self, id: &str) -> Result<Vec<u8>, GmailError> {
        self.client.raw_message(id)
    }

    /// The Gmail label id for a name. The name is the contract; the id is
    /// opaque and can change if the label is recreated.
    pub fn label_id(&self, name: &str) -> Result<String, GmailError> {
        self.client
            .list_labels()?
            .into_iter()
            .find(|label| label.name == name)
            .map(|label| label.id)
            .ok_or_else(|| GmailError::Malformed(format!("label `{name}` does not exist")))
    }

    /// Every message id under a label name, fully paginated.
    pub fn label_message_ids(&self, name: &str) -> Result<Vec<String>, GmailError> {
        let id = self.label_id(name)?;
        self.message_ids(&id)
    }

    /// The newest `limit` messages under a label name, for `abmx receipt samples`.
    ///
    /// Sampling is authoring evidence, not a sync. It deliberately ignores
    /// `[labels].since`: a quiet import window must not starve a parser of
    /// samples. The label search itself is bounded by `limit`, so this does not
    /// paginate the whole label first.
    pub fn sample_label(
        &self,
        label_name: &str,
        limit: usize,
    ) -> Result<Vec<SampleMessage>, GmailError> {
        self.client.sample_label(label_name, limit)
    }
}

impl Fetcher for GmailFetcher {
    fn name(&self) -> &str {
        "gmail"
    }

    fn fetch(&self, request: FetchRequest<'_>) -> abmx_core::Result<FetchBatch> {
        if request.labels.is_empty() {
            return Ok(FetchBatch::default());
        }

        let labels = self.client.list_labels()?;
        let by_name: BTreeMap<&str, &str> = labels
            .iter()
            .map(|label| (label.name.as_str(), label.id.as_str()))
            .collect();

        // Keep newest-first order: Gmail lists messages newest first, and a
        // `--limit` should take the newest unseen messages, not an arbitrary id
        // order. `tagged_by_id` detects a message carrying two labels.
        let mut tagged: Vec<(String, String)> = Vec::new();
        let mut tagged_by_id: BTreeMap<String, String> = BTreeMap::new();
        let mut already_seen = 0usize;
        let mut counted_seen: HashSet<String> = HashSet::new();

        'labels: for name in request.labels {
            let Some(id) = by_name.get(name.as_str()) else {
                return Err(abmx_core::Error::Fetch(format!(
                    "gmail label `{name}` does not exist"
                )));
            };
            for message_id in self.message_ids(id)? {
                let key = format!("gmail:{message_id}");
                if request.skip.is_some_and(|skip| skip.contains(&key)) {
                    if counted_seen.insert(message_id) {
                        already_seen += 1;
                    }
                    continue;
                }

                if let Some(existing) = tagged_by_id.get(&message_id) {
                    if existing != name {
                        return Err(abmx_core::Error::Fetch(format!(
                            "gmail message {message_id} carries two abmx labels (`{existing}` and `{name}`)"
                        )));
                    }
                    continue;
                }

                tagged_by_id.insert(message_id.clone(), name.clone());
                tagged.push((message_id, name.clone()));

                if let Some(limit) = request.limit {
                    if tagged.len() >= limit {
                        break 'labels;
                    }
                }
            }
        }

        if tagged.len() > self.max_messages {
            return Err(abmx_core::Error::Fetch(format!(
                "{} labeled messages exceed max_messages={}; raise it or narrow [labels]",
                tagged.len(),
                self.max_messages
            )));
        }

        let mut messages = Vec::with_capacity(tagged.len());
        let mut skipped = 0usize;
        for (id, label) in tagged {
            match self.client.raw_message(&id) {
                Ok(bytes) => messages.push(RawMessage::new(
                    MessageKey::new(format!("gmail:{id}")),
                    label,
                    format!("gmail:{id}"),
                    bytes,
                )),
                // Listed but gone by the time we asked: deleted or moved.
                Err(GmailError::Api { status: 404, .. }) => skipped += 1,
                Err(error) => return Err(error.into()),
            }
        }

        Ok(FetchBatch {
            messages,
            skipped,
            already_seen,
        })
    }
}

impl From<GmailError> for abmx_core::Error {
    fn from(error: GmailError) -> Self {
        abmx_core::Error::Fetch(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::{AgeUnit, Since};

    #[test]
    fn relative_windows_use_gmail_newer_than() {
        let since: Since = "45d".parse().unwrap();
        assert_eq!(since.query_term(), "newer_than:45d");
        assert_eq!(since.to_string(), "45d");

        let since: Since = "-120d".parse().unwrap();
        assert_eq!(since.query_term(), "newer_than:120d");

        let since: Since = "4w".parse().unwrap();
        assert_eq!(since.query_term(), "newer_than:28d");

        let since: Since = "6m".parse().unwrap();
        assert_eq!(since.query_term(), "newer_than:6m");
        assert_eq!(
            since,
            Since::Age {
                count: 6,
                unit: AgeUnit::Months
            }
        );
    }

    #[test]
    fn absolute_dates_keep_the_inclusive_after_term() {
        let since: Since = "2026-10-19".parse().unwrap();
        assert_eq!(since.query_term(), "after:2026/10/18");
        assert_eq!(since.to_string(), "2026-10-19");
    }

    #[test]
    fn invalid_windows_are_rejected() {
        for value in ["", "0d", "30", "abc", "30z", "-0d"] {
            assert!(value.parse::<Since>().is_err(), "{value}");
        }
    }
}
