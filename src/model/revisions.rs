//! Saved versions of main components. Undo history ends with the session, so each page keeps
//! a list of its mains' past versions in its file, and any of them can be restored.

use super::{Node, NodeId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Revisions kept per main; the oldest go first.
pub const MAX_REVISIONS: usize = 50;
/// The user's edits to one main this close together share a revision, so a drag or a run of
/// nudges is one entry.
pub const USER_DEBOUNCE_MS: u64 = 30_000;
/// Labels a revision lists before it stops adding the labels of edits folded into it.
const MAX_LABELS: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Author {
    User,
    /// An MCP client, by its display name.
    Agent(String),
    /// The state a main was in when its history started.
    Unknown,
}

impl Author {
    pub fn label(&self) -> &str {
        match self {
            Author::User => "You",
            Author::Agent(name) => name,
            Author::Unknown => "Earlier",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Revision {
    /// Counts up per main.
    pub id: u32,
    /// Unix ms of the last edit it holds.
    pub time: u64,
    pub author: Author,
    /// The undo labels of the edits it holds, such as "Move, Fill".
    pub summary: String,
    /// The main, with no parent and at 0,0, then its layers, parents before children.
    pub nodes: Vec<Node>,
    /// No later edit folds into it, as with a restore.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sealed: bool,
    /// The MCP call that made it: edits in one call share a revision. Not saved.
    #[serde(skip)]
    pub call: Option<u64>,
}

/// One edit to a main, ready to record.
pub struct Edit<'a> {
    pub author: Author,
    pub call: Option<u64>,
    pub summary: &'a str,
    pub now: u64,
    /// Start a revision no edit folds into, before or after (a restore).
    pub seal: bool,
}

/// The revisions of one page's mains, by main id, oldest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Revisions(BTreeMap<NodeId, Vec<Revision>>);

impl Revisions {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn of(&self, main: NodeId) -> &[Revision] {
        self.0.get(&main).map_or(&[], Vec::as_slice)
    }

    /// Every layer the revisions hold.
    pub fn nodes(&self) -> impl Iterator<Item = &Node> {
        self.0.values().flatten().flat_map(|r| &r.nodes)
    }

    /// The highest layer id the revisions hold, which new layers must stay above so a
    /// restore never meets another layer with its id.
    pub fn max_id(&self) -> u64 {
        self.nodes().map(|n| n.id.0).max().unwrap_or(0)
    }

    /// Record `snapshot` as `main`'s latest state. `before` is the state before the edit,
    /// kept as the first revision when the main has none yet. Returns false when nothing
    /// changed since the latest revision.
    pub fn record(
        &mut self,
        main: NodeId,
        snapshot: Vec<Node>,
        before: Option<Vec<Node>>,
        e: Edit,
    ) -> bool {
        let list = self.0.entry(main).or_default();
        let same = match list.last() {
            Some(r) => r.nodes == snapshot,
            None => before.as_ref() == Some(&snapshot),
        };
        if same {
            if list.is_empty() {
                self.0.remove(&main);
            }
            return false;
        }
        if list.is_empty()
            && let Some(before) = before
        {
            list.push(Revision {
                id: 1,
                time: e.now,
                author: Author::Unknown,
                summary: "Before revision history".into(),
                nodes: before,
                sealed: false,
                call: None,
            });
        }
        if let Some(last) = list.last_mut()
            && !e.seal
            && !last.sealed
            && last.author == e.author
            && match e.call {
                Some(c) => last.call == Some(c),
                None => last.call.is_none() && e.now.saturating_sub(last.time) < USER_DEBOUNCE_MS,
            }
        {
            last.nodes = snapshot;
            last.time = e.now;
            let labels = last.summary.split(", ").collect::<Vec<_>>();
            if !labels.contains(&e.summary) && labels.len() < MAX_LABELS {
                last.summary = format!("{}, {}", last.summary, e.summary);
            }
            // Kept even when it now matches the one before, so ids are never reused.
            return true;
        }
        let id = list.last().map_or(1, |r| r.id + 1);
        list.push(Revision {
            id,
            time: e.now,
            author: e.author,
            summary: e.summary.into(),
            nodes: snapshot,
            sealed: e.seal,
            call: e.call,
        });
        if list.len() > MAX_REVISIONS {
            list.remove(0);
        }
        true
    }
}

/// `main` and its layers as a revision stores them, reading nodes through `get`. None when
/// `get` has no main component by that id.
pub fn snapshot(main: NodeId, get: impl Fn(NodeId) -> Option<Node>) -> Option<Vec<Node>> {
    let mut root = get(main).filter(|m| m.component)?;
    root.parent = None;
    root.rect.x = 0.0;
    root.rect.y = 0.0;
    let mut out = vec![root];
    let mut i = 0;
    while i < out.len() {
        let kids = out[i].children.clone();
        out.extend(kids.into_iter().filter_map(&get));
        i += 1;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Rect;
    use crate::model::NodeKind;

    fn main_with(w: f64) -> Vec<Node> {
        let mut n = Node::new(
            NodeId(1),
            NodeKind::Frame { clip: true },
            Rect::new(0.0, 0.0, w, 10.0),
        );
        n.component = true;
        vec![n]
    }

    fn edit(author: Author, call: Option<u64>, summary: &str, now: u64) -> Edit<'_> {
        Edit {
            author,
            call,
            summary,
            now,
            seal: false,
        }
    }

    #[test]
    fn user_edits_close_together_share_a_revision() {
        let mut r = Revisions::default();
        let m = NodeId(1);
        r.record(m, main_with(1.0), None, edit(Author::User, None, "Move", 0));
        r.record(
            m,
            main_with(2.0),
            None,
            edit(Author::User, None, "Fill", 1_000),
        );
        assert_eq!(r.of(m).len(), 1);
        assert_eq!(r.of(m)[0].summary, "Move, Fill");
        assert_eq!(r.of(m)[0].nodes, main_with(2.0));
        r.record(
            m,
            main_with(3.0),
            None,
            edit(Author::User, None, "Fill", 40_000),
        );
        assert_eq!(r.of(m).len(), 2, "a later edit starts a new revision");
    }

    #[test]
    fn ids_are_never_reused() {
        let mut r = Revisions::default();
        let m = NodeId(1);
        let agent = |call| edit(Author::Agent("Codex".into()), Some(call), "Edit", 0);
        r.record(m, main_with(1.0), None, agent(1));
        r.record(m, main_with(2.0), None, edit(Author::User, None, "Fill", 0));
        r.record(
            m,
            main_with(1.0),
            None,
            edit(Author::User, None, "Undo Fill", 1),
        );
        r.record(m, main_with(3.0), None, agent(2));
        let ids: Vec<u32> = r.of(m).iter().map(|x| x.id).collect();
        assert_eq!(ids, [1, 2, 3], "revision 2 still means the user's edit");
    }

    #[test]
    fn each_agent_call_gets_its_own_revision() {
        let mut r = Revisions::default();
        let m = NodeId(1);
        let agent = || Author::Agent("Claude Code".into());
        r.record(m, main_with(1.0), None, edit(agent(), Some(7), "Write", 0));
        r.record(m, main_with(2.0), None, edit(agent(), Some(7), "Style", 10));
        r.record(m, main_with(3.0), None, edit(agent(), Some(8), "Style", 20));
        let ids: Vec<u32> = r.of(m).iter().map(|x| x.id).collect();
        assert_eq!(ids, [1, 2]);
    }

    #[test]
    fn the_first_edit_keeps_the_state_before_it() {
        let mut r = Revisions::default();
        let m = NodeId(1);
        let before = Some(main_with(1.0));
        r.record(
            m,
            main_with(2.0),
            before,
            edit(Author::User, None, "Fill", 0),
        );
        assert_eq!(r.of(m).len(), 2);
        assert_eq!(r.of(m)[0].author, Author::Unknown);
        assert_eq!(r.of(m)[0].nodes, main_with(1.0));
        assert!(!r.record(m, main_with(2.0), None, edit(Author::User, None, "x", 0)));
    }

    #[test]
    fn an_edit_that_changes_nothing_starts_no_history() {
        let mut r = Revisions::default();
        let m = NodeId(1);
        let moved = edit(Author::User, None, "Move", 0);
        assert!(!r.record(m, main_with(1.0), Some(main_with(1.0)), moved));
        assert!(r.is_empty());
    }

    #[test]
    fn nothing_folds_into_a_restore_even_after_reopening() {
        let mut r = Revisions::default();
        let m = NodeId(1);
        r.record(m, main_with(1.0), None, edit(Author::User, None, "Fill", 0));
        let restore = Edit {
            seal: true,
            ..edit(Author::User, None, "Restore", 1)
        };
        r.record(m, main_with(2.0), None, restore);
        let mut r: Revisions = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        r.record(m, main_with(3.0), None, edit(Author::User, None, "Fill", 2));
        let ids: Vec<u32> = r.of(m).iter().map(|x| x.id).collect();
        assert_eq!(ids, [1, 2, 3]);
    }

    #[test]
    fn saves_and_loads() {
        let mut r = Revisions::default();
        r.record(
            NodeId(4),
            main_with(1.0),
            None,
            edit(Author::User, None, "A", 5),
        );
        let agent = Author::Agent("Codex".into());
        r.record(
            NodeId(4),
            main_with(2.0),
            None,
            edit(agent, Some(1), "B", 6),
        );
        let s = serde_json::to_string(&r).unwrap();
        let back: Revisions = serde_json::from_str(&s).unwrap();
        assert_eq!(back.of(NodeId(4))[1].author, Author::Agent("Codex".into()));
        assert_eq!(back.of(NodeId(4))[1].call, None, "call stamps aren't saved");
        assert_eq!(back.of(NodeId(4))[0], r.of(NodeId(4))[0]);
    }
}
