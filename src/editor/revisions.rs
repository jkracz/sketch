//! Revision history of main components (`model::revisions`). Every commit, undo and redo
//! records the mains it changed, and a restore puts a main back as a revision left it, as one
//! undo step that syncs its instances like any other edit to the main.

use super::Editor;
use crate::history::{Recording, Tx};
use crate::model::revisions::{self, Author, Edit, Revision};
use crate::model::{Document, Node, NodeId, NodeKind};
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

    /// Record the current state of `mains` on the current page, after a transaction that
    /// began at stamp `opened` (`Recording::opened`).
    pub(super) fn record_revisions(
        &mut self,
        mains: Vec<(NodeId, Option<Vec<Node>>)>,
        summary: &str,
        opened: u64,
    ) {
        let (author, call) = match &self.agent_call {
            // A transaction the user opened before the agent's call began stays theirs.
            Some((name, call)) if opened > *call => (Author::Agent(name.clone()), Some(*call)),
            _ => (Author::User, None),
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
                // A restore is a revision of its own: edits before or after it don't fold in.
                seal: self.restoring,
            };
            self.pages[page].revisions.record(m, snap, before, e);
        }
    }

    /// After an undo (`undone`) or redo: record the mains it changed.
    pub(super) fn record_history_step(&mut self, undone: bool, summary: &str) {
        self.reserve_revision_ids();
        let ids = self.history.last_touched(undone);
        let mains = mains_of(&self.doc, ids).into_iter().map(|m| (m, None));
        self.record_revisions(mains.collect(), summary, u64::MAX);
    }

    /// Whether putting `nodes` in place of main `main` of the current page would make a
    /// component hold an instance of itself, at any depth.
    fn would_nest(&self, main: NodeId, nodes: &[Node]) -> bool {
        let cur = self.current_page();
        let gone: HashSet<NodeId> = self.doc.subtree(main).into_iter().collect();
        let snap: HashMap<NodeId, &Node> = nodes.iter().map(|n| (n.id, n)).collect();
        // Layers as they would be after the restore.
        let get = |p: usize, id: NodeId| -> Option<&Node> {
            if p == cur
                && let Some(n) = snap.get(&id)
            {
                return Some(*n);
            }
            let skip = p == cur && gone.contains(&id);
            (!skip).then(|| self.page_doc(p).get(id)).flatten()
        };
        // The mains instances inside main `m` follow; a link without a page is to page `p`.
        let deps = |(p, m): (usize, NodeId)| -> Vec<(usize, NodeId)> {
            let mut out = Vec::new();
            let mut todo = vec![m];
            while let Some(id) = todo.pop() {
                let Some(n) = get(p, id) else { continue };
                todo.extend(n.children.iter().copied());
                let Some(l) = n.instance.as_ref().filter(|l| l.component.is_none()) else {
                    continue;
                };
                let q = match &l.page {
                    None => Some(p),
                    Some(pid) => self.pages.iter().position(|x| x.id == *pid),
                };
                if let Some(q) = q
                    && get(q, l.main).is_some_and(|t| t.component)
                {
                    out.push((q, l.main));
                }
            }
            out
        };
        // Depth-first search for a cycle from the restored mains and the mains around them.
        let mut starts: Vec<(usize, NodeId)> = (nodes.iter())
            .filter(|n| n.component)
            .map(|n| (cur, n.id))
            .collect();
        let around = self.doc.ancestors(main).into_iter();
        starts.extend(
            around
                .filter(|a| self.doc.get(*a).is_some_and(|n| n.component))
                .map(|a| (cur, a)),
        );
        let mut done = HashSet::new();
        for s in starts {
            let mut path: Vec<(usize, NodeId)> = Vec::new();
            let mut stack = vec![(s, false)];
            while let Some((m, leaving)) = stack.pop() {
                if leaving {
                    path.pop();
                    done.insert(m);
                    continue;
                }
                if path.contains(&m) {
                    return true;
                }
                if done.contains(&m) {
                    continue;
                }
                path.push(m);
                stack.push((m, true));
                stack.extend(deps(m).into_iter().map(|d| (d, false)));
            }
        }
        false
    }

    /// A revision's `nodes` for main `main`, with fresh ids for layers whose ids belong to
    /// other layers on the page now, such as a layer moved out of the main since.
    fn fresh_ids(&mut self, main: NodeId, nodes: Vec<Node>) -> Vec<Node> {
        let current: HashSet<NodeId> = self.doc.subtree(main).into_iter().collect();
        let mut fresh: HashMap<NodeId, NodeId> = HashMap::new();
        for n in &nodes {
            if !current.contains(&n.id) && self.doc.get(n.id).is_some() {
                fresh.insert(n.id, self.doc.alloc_id());
            }
        }
        let id = |i: NodeId| fresh.get(&i).copied().unwrap_or(i);
        (nodes.into_iter())
            .map(|mut n| {
                n.id = id(n.id);
                n.parent = n.parent.map(id);
                n.children = n.children.into_iter().map(id).collect();
                // Arrows inside the main follow the layers they join. Instances keep
                // following the mains they were made from.
                if let NodeKind::Connector { start, end, .. } = &mut n.kind {
                    for b in [start, end].into_iter().flatten() {
                        b.node = id(b.node);
                    }
                }
                n
            })
            .collect()
    }

    /// Undo rewinds `next_id`: keep new layers off the ids revisions hold.
    fn reserve_revision_ids(&mut self) {
        let top = self.pages[self.current_page()].revisions.max_id();
        self.doc.next_id = self.doc.next_id.max(top + 1);
    }

    /// Put main `main` of the current page back as revision `id` left it, keeping where the
    /// main sits, as one undo step. Instances follow and keep their overrides. Returns the
    /// main's latest revision id afterwards.
    pub fn restore_revision(&mut self, main: NodeId, id: u32) -> Result<u32, String> {
        if !self.doc.get(main).is_some_and(|n| n.component) {
            return Err(format!("node {} is not a main component", main.0));
        }
        // A drag in progress would write its starting layers back over the restore.
        if self.is_busy() && self.lent_page.is_none() {
            return Err("the user is dragging on this page; try again in a moment".into());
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
        self.reserve_revision_ids();
        let nodes = self.fresh_ids(main, nodes);
        if self.would_nest(main, &nodes) {
            return Err(format!(
                "revision {id} holds an instance of a component that now holds this one, so \
                 restoring it would nest the component in itself"
            ));
        }
        self.begin(&format!("Restore revision {id}"));
        restore(&mut self.tx(), main, nodes);
        // Bound tokens may have changed since: show their current values, so the commit
        // keeps the bindings.
        self.write_stale_values();
        self.restoring = true;
        self.commit();
        self.restoring = false;
        let doc = &self.doc;
        self.selection.retain(|s| doc.nodes.contains_key(s));
        Ok(self.revisions(page, main).last().map_or(id, |r| r.id))
    }
}

/// Replace `main` and its layers with `nodes`, keeping the main's parent and position.
fn restore(tx: &mut Tx, main: NodeId, nodes: Vec<Node>) {
    let Some(now) = tx.doc().get(main).cloned() else {
        return;
    };
    let keep: HashSet<NodeId> = nodes.iter().map(|n| n.id).collect();
    for c in tx
        .doc()
        .subtree(main)
        .into_iter()
        .filter(|c| !keep.contains(c))
    {
        tx.remove(c);
    }
    for mut n in nodes {
        if n.id == main {
            n.parent = now.parent;
            n.rect.x = now.rect.x;
            n.rect.y = now.rect.y;
        }
        tx.put(n);
    }
}
