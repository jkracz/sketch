//! Revision history of main components (`model::revisions`). Every commit, undo and redo
//! records the mains it changed, and a restore puts a main back as a revision left it, as one
//! undo step that syncs its instances like any other edit to the main.

use super::Editor;
use crate::history::{Recording, Tx};
use crate::model::revisions::{self, Author, Edit, Revision};
use crate::model::{Document, Node, NodeId};
use std::collections::{HashMap, HashSet};

/// Mains among `ids` and their ancestors.
fn mains_of(doc: &Document, ids: impl IntoIterator<Item = NodeId>) -> Vec<NodeId> {
    let mut out = Vec::new();
    for id in ids.into_iter().filter(|id| doc.get(*id).is_some()) {
        for a in std::iter::once(id).chain(doc.ancestors(id)) {
            if doc.get(a).is_some_and(|n| n.component) && !out.contains(&a) {
                out.push(a);
            }
        }
    }
    out
}

impl Editor {
    /// The revisions of main `main` on page `page`, oldest first.
    pub fn revisions(&self, page: usize, main: NodeId) -> &[Revision] {
        self.pages.get(page).map_or(&[], |p| p.revisions.of(main))
    }

    /// Before `rec` commits: the mains it changed, each with its state before the edit when
    /// it has no revisions yet.
    pub(super) fn edited_mains(&self, rec: &Recording) -> Vec<(NodeId, Option<Vec<Node>>)> {
        let doc = &self.doc;
        let seeds = rec.touched().iter().flat_map(|id| {
            let before = rec.before(*id).and_then(Option::as_ref);
            let now = doc.get(*id);
            [
                Some(*id),
                before.and_then(|n| n.parent),
                now.and_then(|n| n.parent),
            ]
        });
        let page = &self.pages[self.current_page()].revisions;
        (mains_of(doc, seeds.flatten()).into_iter())
            .map(|m| {
                let before = page.of(m).is_empty().then(|| {
                    revisions::snapshot(m, |id| match rec.before(id) {
                        Some(b) => b.clone(),
                        None => doc.get(id).cloned(),
                    })
                });
                (m, before.flatten())
            })
            .collect()
    }

    /// Record the current state of `mains` on the current page.
    pub(super) fn record_revisions(
        &mut self,
        mains: Vec<(NodeId, Option<Vec<Node>>)>,
        summary: &str,
    ) {
        let (author, call) = match &self.agent_call {
            Some((name, call)) => (Author::Agent(name.clone()), Some(*call)),
            None => (Author::User, None),
        };
        let now = crate::project::now_ms();
        let page = self.current_page();
        for (m, before) in mains {
            let Some(snap) = revisions::snapshot(m, |id| self.doc.get(id).cloned()) else {
                continue;
            };
            let author = author.clone();
            let e = Edit {
                author,
                call,
                summary,
                now,
            };
            self.pages[page].revisions.record(m, snap, before, e);
        }
    }

    /// After an undo (`undone`) or redo: record the mains it changed.
    pub(super) fn record_history_step(&mut self, undone: bool, summary: &str) {
        let ids = self.history.last_touched(undone);
        let mains = mains_of(&self.doc, ids).into_iter().map(|m| (m, None));
        self.record_revisions(mains.collect(), summary);
    }

    /// Put main `main` of the current page back as revision `id` left it, keeping where the
    /// main sits, as one undo step. Instances follow and keep their overrides. Returns the
    /// main's latest revision id afterwards.
    pub fn restore_revision(&mut self, main: NodeId, id: u32) -> Result<u32, String> {
        if !self.doc.get(main).is_some_and(|n| n.component) {
            return Err(format!("node {} is not a main component", main.0));
        }
        let page = self.current_page();
        let list = self.revisions(page, main);
        let Some(rev) = list.iter().find(|r| r.id == id) else {
            let ids: Vec<String> = list.iter().map(|r| r.id.to_string()).collect();
            return Err(format!(
                "the component has no revision {id}; its revisions are [{}]",
                ids.join(", ")
            ));
        };
        let nodes = rev.nodes.clone();
        self.edit(&format!("Restore revision {id}"), |tx| {
            restore(tx, main, nodes)
        });
        let doc = &self.doc;
        self.selection.retain(|s| doc.nodes.contains_key(s));
        Ok(self.revisions(page, main).last().map_or(id, |r| r.id))
    }
}

/// Replace `main` and its layers with a revision's `nodes`, keeping the main's parent and
/// position.
fn restore(tx: &mut Tx, main: NodeId, nodes: Vec<Node>) {
    let Some(now) = tx.doc().get(main).cloned() else {
        return;
    };
    let current: HashSet<NodeId> = tx.doc().subtree(main).into_iter().collect();
    // A layer deleted since then may have lost its id to a newer layer on the page.
    let mut fresh: HashMap<NodeId, NodeId> = HashMap::new();
    for n in &nodes {
        if !current.contains(&n.id) && tx.doc().get(n.id).is_some() {
            let id = tx.alloc_id();
            fresh.insert(n.id, id);
        }
    }
    let id = |i: NodeId| fresh.get(&i).copied().unwrap_or(i);
    let keep: HashSet<NodeId> = nodes.iter().map(|n| id(n.id)).collect();
    for c in current.iter().filter(|c| !keep.contains(c)) {
        tx.remove(*c);
    }
    let top = keep.iter().map(|i| i.0).max().unwrap_or(0);
    for mut n in nodes {
        n.id = id(n.id);
        n.parent = n.parent.map(id);
        n.children = n.children.into_iter().map(id).collect();
        if n.id == main {
            n.parent = now.parent;
            n.rect.x = now.rect.x;
            n.rect.y = now.rect.y;
        }
        tx.put(n);
    }
    tx.doc.next_id = tx.doc.next_id.max(top + 1);
}
