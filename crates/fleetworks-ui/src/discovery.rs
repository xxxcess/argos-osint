//! Local, reversible discovery over the current product's bounded evidence window.
//! Only the caller can resolve a source ID or open an authorized inspector.

mod controls;
mod model;
mod sky;

use rune::{El, Tx};
use rune_kit::Kit;

use self::controls::Panel;
use self::model::{Analysis, Path};

type Access<S> = fn(&mut S) -> Option<&mut Session>;

/// A source reference and its permitted display fields. No lookups happen in this crate.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Observation {
    /// Unique within the source snapshot. Ambiguous references are rejected.
    pub id: String,
    pub label: String,
    /// Comparable family, including unit or metric where applicable.
    pub kind: String,
    pub detail: String,
    /// Recorded event time only. Undated observations are compared separately.
    pub at_ms: Option<i64>,
    /// Namespace the key by source and entity type to prevent accidental joins.
    pub identity: Option<String>,
    /// Comparable measurement within this kind, if one exists.
    pub value: Option<f64>,
}

/// In-memory controls owned by one dataset or monitoring scope.
/// Drop the session on scope or authorization changes.
#[derive(Clone, Debug)]
pub struct Session {
    path: Path,
    undo: Vec<Path>,
    saved: Option<Path>,
    inspected: Option<String>,
    page: usize,
    match_page: usize,
    step: usize,
    activity: bool,
    isolated: bool,
    turn: f32,
    zoom: f32,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            path: Path::default(),
            undo: Vec::new(),
            saved: None,
            inspected: None,
            page: 0,
            match_page: 0,
            step: 2,
            activity: false,
            isolated: false,
            turn: 0.,
            zoom: 1.,
        }
    }
}

impl Session {
    fn edit(&mut self, change: impl FnOnce(&mut Path)) {
        if self.undo.len() >= 32 {
            self.undo.remove(0);
        }
        self.undo.push(self.path.clone());
        change(&mut self.path);
        self.inspected = None;
        self.match_page = 0;
        self.page = 0;
        self.step = 4;
    }

    fn choose(&mut self, key: String) {
        self.edit(|path| {
            path.group = Some(key);
            path.seed = None;
            path.votes.clear();
        });
        self.step = 2;
    }

    fn inspect(&mut self, id: String) {
        self.inspected = Some(id);
        self.step = 1;
    }

    fn undo(&mut self) {
        if let Some(path) = self.undo.pop() {
            self.path = path;
            self.inspected = None;
            self.match_page = 0;
            self.page = 0;
            self.step = 2;
        }
    }
}

/// Render Discover, Guide and Investigate inside the product's scrolling content.
/// The caller supplies at most 256 visible records and rechecks access on source open.
pub fn view<S: 'static>(
    session: &Session,
    mut rows: Vec<Observation>,
    width: f32,
    kit: &Kit,
    access: fn(&mut S) -> Option<&mut Session>,
    open: fn(&mut S, &str, &mut Tx),
) -> El {
    rows.truncate(256);
    let analysis = Analysis::new(&rows, &session.path);
    Panel {
        session,
        kit,
        access,
        open,
        analysis,
    }
    .render(width)
}

#[cfg(test)]
mod tests;
