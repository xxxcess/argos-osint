//! Local, reversible discovery over the current product's bounded evidence window.
//! Only the caller can resolve a source ID or open an authorized inspector.

mod caption;
mod controls;
mod model;
mod sky;
mod traversal;

use rune::{El, Tx};
use rune_kit::Kit;

pub use self::caption::Evidence;
use self::controls::Panel;
use self::model::{Analysis, Destination, Path};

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
    /// Source semantics for the explanation only. Does not change ranking.
    pub evidence: Evidence,
}

#[derive(Clone, Debug)]
struct Visit {
    path: Path,
    inspected: Option<String>,
    page: usize,
    overlap: Option<(String, String)>,
}

/// A resolved step, built from the current window instead of retained evidence.
struct TrailStop {
    index: usize,
    label: String,
    detail: String,
}

/// In-memory controls owned by one dataset or monitoring scope.
/// Drop the session on scope or authorization changes.
#[derive(Clone, Debug)]
pub struct Session {
    path: Path,
    inspected: Option<String>,
    page: usize,
    undo: Vec<Visit>,
    saved: Option<Visit>,
    isolated: bool,
    turn: f32,
    zoom: f32,
    repaint_epoch: u64,
    pinned: Option<String>,
    threshold: Option<String>,
    group_pin: Option<String>,
    group_pair: Option<String>,
    inlay: bool,
    details: bool,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            path: Path::default(),
            undo: Vec::new(),
            saved: None,
            inspected: None,
            page: 0,
            isolated: false,
            turn: 0.,
            zoom: 1.,
            repaint_epoch: 0,
            pinned: None,
            threshold: None,
            group_pin: None,
            group_pair: None,
            inlay: false,
            details: false,
        }
    }
}

impl Session {
    /// Monotonic counter incremented by [`Self::reset_visualization`] so
    /// projected Rune canvases discard retained state and repaint cleanly.
    #[must_use]
    pub fn repaint_epoch(&self) -> u64 {
        self.repaint_epoch
    }

    /// Resets all discovery state back to defaults and advances
    /// [`Self::repaint_epoch`] to force a clean repaint of projected views.
    pub fn reset_visualization(&mut self) {
        let repaint_epoch = self.repaint_epoch.wrapping_add(1);
        *self = Self {
            repaint_epoch,
            ..Self::default()
        };
    }

    /// The explicit source key, if any. Recheck the live scope before using it.
    #[must_use]
    pub fn selected_id(&self) -> Option<&str> {
        self.inspected.as_deref().or({
            if self.path.custom {
                self.path.seed.as_deref()
            } else {
                None
            }
        })
    }

    fn toggle_inlay(&mut self) {
        self.inlay = !self.inlay;
    }

    fn rewind(&mut self, index: usize) {
        if let Some(step) = self.undo.get(index).cloned() {
            self.undo.truncate(index);
            self.restore(step);
            self.inlay = false;
        }
    }

    fn visit(&self) -> Visit {
        Visit {
            path: self.path.clone(),
            inspected: self.inspected.clone(),
            page: self.page,
            overlap: self.group_pin.clone().zip(self.group_pair.clone()),
        }
    }

    fn remember(&mut self) {
        if self.undo.len() >= 32 {
            self.undo.remove(0);
        }
        self.undo.push(self.visit());
    }

    fn edit(&mut self, change: impl FnOnce(&mut Path)) {
        self.remember();
        self.group_pair = None;
        change(&mut self.path);
        self.inspected = None;
        self.page = 0;
    }

    fn choose(&mut self, key: String) {
        self.edit(|path| {
            path.group = Some(key);
            path.seed = None;
            path.voted_seed = None;
            path.votes.clear();
        });
    }

    fn inspect(&mut self, id: String) {
        if self.inspected.as_ref() != Some(&id) {
            self.remember();
            self.inspected = Some(id);
        }
    }

    fn follow(&mut self, target: &Destination) {
        self.edit(|p| {
            if !p.custom {
                *p = Path::default();
            }
            p.rare = Some(target.rare);
            p.custom = true;
            p.group = Some(target.group.clone());
            p.seed = Some(target.id.clone());
            p.voted_seed = None;
            p.votes.clear();
        });
        self.page = target.page;
    }

    fn restore(&mut self, visit: Visit) {
        // Keep the focus group across region jumps without reviving a removed pin.
        self.group_pair = visit
            .overlap
            .filter(|(pin, _)| self.group_pin.as_ref() == Some(pin))
            .map(|(_, focus)| focus);
        self.path = visit.path;
        self.inspected = visit.inspected;
        self.page = visit.page;
    }

    fn undo(&mut self) {
        if let Some(visit) = self.undo.pop() {
            self.restore(visit);
        }
    }

    fn reset(&mut self) {
        self.reset_visualization();
    }
}

/// Remember the originating source control when opening a separate inspector.
/// Ignore unrelated focus keys and never use a label or source ID as a UI key.
#[must_use]
pub fn source_opener(focused: Option<&str>) -> Option<&'static str> {
    [
        "discovery-source",
        "discovery-match-source",
        "patterns-only-a",
        "patterns-shared",
        "patterns-only-b",
    ]
    .into_iter()
    .find(|key| Some(*key) == focused)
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
