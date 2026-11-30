//! Bounded UTC-date article browsing through the connected backend.

use std::collections::HashSet;

use chrono::NaiveDate;
use chrono::Utc;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::Client;
use fleetworks_contracts::ClientError;
use rune::TextEdit;
use serde::Deserialize;
use serde::Serialize;

use crate::app::Load;
use crate::app::State;
use crate::connection::GatewayEffects;
use crate::connection::RequestTask;

const ARTICLES_PATH: &str = "/api/v1/articles";
const PAGE_SIZE: u16 = 20;
const MAX_PAGES: usize = 12;
const MAX_ROWS: usize = 200;
const MAX_CURSOR_BYTES: usize = 4096;

/// The article list displays only discovery metadata.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub(crate) struct ArticleRow {
    #[serde(alias = "article_id")]
    pub(crate) id: String,
    pub(crate) run_id: String,
    pub(crate) title: String,
    pub(crate) source_name: String,
    pub(crate) published_at: String,
    #[serde(default)]
    pub(crate) excerpt: Option<String>,
}

#[derive(Debug, Default)]
pub(crate) struct ArticleResults {
    pub(crate) rows: Vec<ArticleRow>,
    pub(crate) truncated: bool,
}

#[derive(Deserialize)]
struct ArticlePage {
    rows: Vec<ArticleRow>,
    next_cursor: Option<String>,
    #[serde(default)]
    truncated: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Authority {
    connection_epoch: u64,
    origin_revision: u64,
}

struct ArticleRequest {
    authority: Authority,
    revision: u64,
    day: String,
    cursor: Option<String>,
}

/// Article pages for the selected day and authorized backend.
pub(crate) struct ArticleBrowse {
    pub(crate) day: TextEdit,
    pub(crate) status: Load<ArticleResults>,
    authority: Option<Authority>,
    applied_day: Option<String>,
    revision: u64,
    in_flight: bool,
    request: Option<RequestTask>,
    next_cursor: Option<String>,
    seen_cursors: HashSet<String>,
    pages: usize,
    tail_error: Option<String>,
}

impl Default for ArticleBrowse {
    fn default() -> Self {
        Self {
            day: TextEdit::new(Utc::now().date_naive().to_string()),
            status: Load::Idle,
            authority: None,
            applied_day: None,
            revision: 0,
            in_flight: false,
            request: None,
            next_cursor: None,
            seen_cursors: HashSet::new(),
            pages: 0,
            tail_error: None,
        }
    }
}

impl ArticleBrowse {
    pub(crate) fn can_load_more(&self) -> bool {
        !self.in_flight && self.next_cursor.is_some() && matches!(self.status, Load::Ready(_))
    }

    pub(crate) fn tail_loading(&self) -> bool {
        self.in_flight && matches!(self.status, Load::Ready(_))
    }

    pub(crate) fn tail_error(&self) -> Option<&str> {
        self.tail_error.as_deref()
    }

    pub(crate) fn can_retry(&self) -> bool {
        self.applied_day.is_some() && matches!(self.status, Load::Failed(_))
    }

    /// The applied UTC run day can differ from the user's unsubmitted draft.
    pub(crate) fn applied_day(&self) -> Option<&str> {
        self.applied_day.as_deref()
    }

    /// Cancel a read and fence any completion already posted to the UI thread.
    pub(crate) fn cancel_pending(&mut self) {
        self.request = None;
        self.in_flight = false;
        self.revision = self.revision.wrapping_add(1);
        if matches!(self.status, Load::Loading) {
            self.status = Load::Idle;
        }
    }

    pub(crate) fn reset(&mut self) {
        self.change_day(None);
        self.authority = None;
    }

    fn sync_authority(&mut self, current: Option<Authority>) -> bool {
        let changed = self.authority.is_some() && self.authority != current;
        if changed {
            self.reset();
        }
        self.authority = current;
        changed
    }

    fn change_day(&mut self, day: Option<String>) {
        self.cancel_pending();
        self.applied_day = day;
        self.status = Load::Idle;
        self.next_cursor = None;
        self.seen_cursors.clear();
        self.pages = 0;
        self.tail_error = None;
    }

    fn start(&mut self, tail: bool) -> Option<ArticleRequest> {
        if self.in_flight {
            return None;
        }
        let authority = self.authority?;
        let day = self.applied_day.clone()?;
        let cursor = if tail {
            Some(self.next_cursor.clone()?)
        } else {
            self.status = Load::Loading;
            None
        };
        self.in_flight = true;
        self.tail_error = None;
        self.revision = self.revision.wrapping_add(1);
        Some(ArticleRequest {
            authority,
            revision: self.revision,
            day,
            cursor,
        })
    }

    fn complete(&mut self, ticket: ArticleRequest, result: Result<ArticlePage, ClientError>) {
        if self.authority != Some(ticket.authority)
            || self.revision != ticket.revision
            || !self.in_flight
        {
            return;
        }
        self.request = None;
        self.in_flight = false;
        match result {
            Ok(page) => self.append(page),
            Err(error)
                if ticket.cursor.is_some()
                    && !matches!(error, ClientError::Status(401 | 403 | 409)) =>
            {
                self.tail_error = Some("More articles could not be loaded.".into());
            }
            Err(error) => {
                self.change_day(Some(ticket.day));
                self.status = Load::Failed(
                    match error {
                        ClientError::Status(401 | 403) => {
                            "The current connection cannot read articles."
                        }
                        ClientError::Status(400) => "The backend rejected this article request.",
                        ClientError::Status(409) => "The article request scope changed. Try again.",
                        _ => "Articles could not be loaded.",
                    }
                    .into(),
                );
            }
        }
    }

    fn append(&mut self, page: ArticlePage) {
        let mut results = match std::mem::replace(&mut self.status, Load::Idle) {
            Load::Ready(existing) => existing,
            _ => ArticleResults::default(),
        };
        let mut seen: HashSet<String> = results.rows.iter().map(|row| row.id.clone()).collect();
        let mut new_rows = page
            .rows
            .into_iter()
            .filter(|row| seen.insert(row.id.clone()));
        let available = MAX_ROWS.saturating_sub(results.rows.len());
        results.rows.extend(new_rows.by_ref().take(available));
        self.pages += 1;

        let can_continue = results.rows.len() < MAX_ROWS && self.pages < MAX_PAGES;
        self.next_cursor = page.next_cursor.as_ref().and_then(|cursor| {
            (can_continue && self.seen_cursors.insert(cursor.clone())).then(|| cursor.clone())
        });
        results.truncated |= page.truncated
            || new_rows.next().is_some()
            || (self.next_cursor.is_none() && page.next_cursor.is_some());
        self.status = Load::Ready(results);
    }
}

impl State {
    pub(crate) fn can_read_articles(&self) -> bool {
        self.permission(Permission::ReadBackend)
    }

    pub(crate) fn poll_article_browse(&mut self) -> bool {
        let current = self.can_read_articles().then(|| Authority {
            connection_epoch: self.connection.epoch,
            origin_revision: self.origin_revision(),
        });
        self.article_browse.sync_authority(current)
    }

    /// Apply the UTC run day through the same list endpoint on either transport.
    pub(crate) fn browse_articles(&mut self) {
        self.poll_article_browse();
        let day = self.article_browse.day.text.trim();
        if day.len() != 10 || NaiveDate::parse_from_str(day, "%Y-%m-%d").is_err() {
            self.article_browse.change_day(None);
            self.article_browse.status = Load::Failed("Enter a date in YYYY-MM-DD format.".into());
            return;
        }
        if self.article_browse.applied_day() == Some(day)
            && !matches!(self.article_browse.status, Load::Idle)
        {
            return;
        }
        let day = day.to_owned();
        self.article_browse.change_day(Some(day));
        self.request_article_page(false);
    }

    pub(crate) fn retry_articles(&mut self) {
        if self.article_browse.can_retry() {
            self.request_article_page(false);
        }
    }

    pub(crate) fn load_more_articles(&mut self) {
        if self.article_browse.can_load_more() {
            self.request_article_page(true);
        }
    }

    fn request_article_page(&mut self, tail: bool) {
        self.poll_article_browse();
        let articles = &mut self.article_browse;
        if articles.authority.is_none() {
            articles.reset();
            articles.status =
                Load::Failed("A connected backend with article access is required.".into());
            return;
        }
        let Some(ticket) = articles.start(tail) else {
            return;
        };
        if self.fixture {
            return;
        }
        let Some((services, client, ui)) = self.services.as_ref().and_then(|services| {
            Some((services, self.client.clone()?, services.ui.get()?.clone()))
        }) else {
            self.article_browse
                .complete(ticket, Err(ClientError::Transport));
            return;
        };
        self.article_browse.request = Some(services.read_articles(ui, client, ticket));
    }
}

#[derive(Serialize)]
struct BrowseQuery<'a> {
    day: &'a str,
    category: &'static str,
    // The typed list request includes this field. Date browsing always sends it empty.
    search: &'static str,
    sort: &'static str,
    limit: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<&'a str>,
}

impl<'a> BrowseQuery<'a> {
    fn new(day: &'a str, cursor: Option<&'a str>) -> Self {
        Self {
            day,
            category: "all",
            search: "",
            sort: "latest",
            limit: PAGE_SIZE,
            cursor,
        }
    }
}

async fn read(client: &Client, ticket: &ArticleRequest) -> Result<ArticlePage, ClientError> {
    let query = BrowseQuery::new(&ticket.day, ticket.cursor.as_deref());
    let mut page: ArticlePage = client.get_with_query(ARTICLES_PATH, &query).await?;
    if page.rows.len() > usize::from(PAGE_SIZE)
        || page
            .next_cursor
            .as_ref()
            .is_some_and(|cursor| cursor.is_empty() || cursor.len() > MAX_CURSOR_BYTES)
    {
        return Err(ClientError::InvalidResponse);
    }
    for row in &mut page.rows {
        if [&row.id, &row.run_id]
            .into_iter()
            .any(|id| id.is_empty() || id.len() > 512 || id.chars().any(char::is_control))
        {
            return Err(ClientError::InvalidResponse);
        }
        row.title = display_text(&row.title, 256);
        row.source_name = display_text(&row.source_name, 96);
        row.published_at = display_text(&row.published_at, 48);
        row.excerpt = row.excerpt.as_deref().map(|text| display_text(text, 480));
    }
    Ok(page)
}

fn display_text(value: &str, limit: usize) -> String {
    value
        .chars()
        .filter(|ch| !ch.is_control())
        .take(limit)
        .collect()
}

impl GatewayEffects {
    fn read_articles(
        &self,
        ui: rune::AppHandle<State>,
        client: Client,
        ticket: ArticleRequest,
    ) -> RequestTask {
        let task = self.runtime.spawn(async move {
            let result = read(&client, &ticket).await;
            ui.update(move |state, _| {
                state.poll_article_browse();
                state.article_browse.complete(ticket, result);
            });
        });
        RequestTask(task.abort_handle())
    }
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::IpcOperation;

    use super::*;

    fn page(ids: &[&str], cursor: Option<&str>) -> ArticlePage {
        ArticlePage {
            rows: ids
                .iter()
                .map(|id| ArticleRow {
                    id: (*id).into(),
                    run_id: "test-run".into(),
                    title: format!("Article {id}"),
                    source_name: "Test source".into(),
                    published_at: "2026-11-27T10:00:00Z".into(),
                    excerpt: None,
                })
                .collect(),
            next_cursor: cursor.map(str::to_owned),
            truncated: false,
        }
    }

    #[test]
    fn browse_day_and_opaque_continuation_decode_through_local_ipc() {
        let cursor = r#"["2026-11-27","2026-11-27","article","test-run"]"#;
        let op = IpcOperation::from_get_with_query(
            ARTICLES_PATH,
            &BrowseQuery::new("2026-11-27", Some(cursor)),
        )
        .unwrap();
        let IpcOperation::ArticlesList(query) = op else {
            panic!("day browse must use the typed article list");
        };
        assert_eq!(query.day, "2026-11-27");
        assert_eq!(query.category, "all");
        assert!(query.search.is_empty());
        assert_eq!(query.sort, "latest");
        assert_eq!(query.cursor.as_deref(), Some(cursor));
        assert_eq!(query.limit, PAGE_SIZE);
    }

    #[test]
    fn tail_retries_keep_rows_and_stop_at_a_repeated_cursor() {
        let mut browse = ArticleBrowse {
            authority: Some(Authority {
                connection_epoch: 1,
                origin_revision: 2,
            }),
            applied_day: Some("2026-11-26".into()),
            ..ArticleBrowse::default()
        };
        let head = browse.start(false).unwrap();
        browse.complete(head, Ok(page(&["a"], Some("20"))));
        let tail = browse.start(true).unwrap();
        browse.complete(tail, Err(ClientError::Timeout));
        assert!(browse.tail_error().is_some());
        assert!(browse.can_load_more());

        let retry = browse.start(true).unwrap();
        assert_eq!(retry.cursor.as_deref(), Some("20"));
        browse.complete(retry, Ok(page(&["a", "b"], Some("20"))));
        let Load::Ready(results) = &browse.status else {
            panic!("a tail retry must preserve the loaded list");
        };
        assert_eq!(results.rows.len(), 2);
        assert_eq!(results.rows[0].id, "a");
        assert_eq!(results.rows[1].id, "b");
        assert!(results.truncated);
        assert!(!browse.can_load_more(), "a repeated cursor must stop");
    }

    #[test]
    fn dates_and_authority_changes_fence_in_flight_articles() {
        let mut browse = ArticleBrowse {
            day: TextEdit::new("2026-11-27"),
            authority: Some(Authority {
                connection_epoch: 1,
                origin_revision: 2,
            }),
            applied_day: Some("2026-11-26".into()),
            ..ArticleBrowse::default()
        };
        let superseded = browse.start(false).unwrap();
        browse.change_day(Some("2026-11-27".into()));
        let current = browse.start(false).unwrap();
        browse.complete(superseded, Ok(page(&["old"], None)));
        assert!(matches!(browse.status, Load::Loading));
        browse.complete(current, Ok(page(&["day"], Some("second"))));
        let Load::Ready(results) = &browse.status else {
            panic!("the current browse response must be accepted");
        };
        assert_eq!(results.rows[0].id, "day");

        let previous_origin = browse
            .start(true)
            .expect("a continuation for the old origin");
        assert!(browse.sync_authority(Some(Authority {
            connection_epoch: 1,
            origin_revision: 3,
        })));
        browse.complete(previous_origin, Ok(page(&["previous origin"], None)));
        assert!(matches!(browse.status, Load::Idle));
        assert_eq!(browse.applied_day(), None);
        assert_eq!(browse.day.text, "2026-11-27");
        assert!(!browse.can_load_more());
    }
}
