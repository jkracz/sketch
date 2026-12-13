//! Component hints in write_html results: repeated markup that could be one component, and
//! markup that matches a component from a design system the file uses. Hints only read what
//! was built; they never change it.

use super::INSTANCE_TAG;
use crate::model::tokens::TokenSet;
use crate::model::{Document, Node, NodeId};
use serde_json::{Value, json};
use std::collections::HashSet;

/// Identical siblings needed before they earn a hint.
const MIN_REPEATS: usize = 3;
/// Share of style values a layer must have in common with a system component to match it.
const MIN_SIMILARITY: f64 = 0.75;
/// Style values a system component needs before anything can match it, so a bare frame
/// with a text layer doesn't match every one-off.
const MIN_FEATURES: usize = 4;

pub(super) enum Hint {
    /// Sibling layers with the same structure and styles.
    Repeated(Vec<NodeId>),
    /// Layers that closely match a system component, by its linked id.
    System(Vec<NodeId>, String),
}

/// A layer tree as values to compare: its shape, and every style value keyed by its path.
struct Tree {
    shape: Vec<String>,
    values: Vec<String>,
    /// `values` minus what a new layer of the same type has anyway.
    own: HashSet<String>,
}

impl Tree {
    fn of(doc: &Document, id: NodeId) -> Tree {
        let mut t = Tree {
            shape: Vec::new(),
            values: Vec::new(),
            own: HashSet::new(),
        };
        t.add(doc, id, "");
        t.values.sort();
        t
    }

    fn add(&mut self, doc: &Document, id: NodeId, path: &str) {
        let Some(n) = doc.get(id) else { return };
        let ty = n.kind.type_name();
        self.shape.push(format!("{path}{ty}:{}", n.children.len()));
        let base: HashSet<String> = values(&Node::new(id, n.kind.clone(), n.rect))
            .into_iter()
            .filter(|v| BASE.iter().any(|b| v.starts_with(b)))
            .collect();
        for v in values(n) {
            if !base.contains(&v) {
                self.own.insert(format!("{path}{v}"));
            }
            self.values.push(format!("{path}{v}"));
        }
        for (i, c) in n.children.iter().enumerate() {
            self.add(doc, *c, &format!("{path}{i}/"));
        }
    }

    fn similarity(&self, o: &Tree) -> f64 {
        let union = self.own.union(&o.own).count();
        if union == 0 {
            return 0.0;
        }
        self.own.intersection(&o.own).count() as f64 / union as f64
    }
}

/// Fields a new layer gets defaults for. Type fields such as font size stay.
const BASE: [&str; 5] = [
    "style.",
    "text_style.",
    "layout_child.",
    "visible=",
    "locked=",
];

/// Not part of how a layer looks, or different in every copy: identity, position, size,
/// text, geometry and bindings (the resolved values stay).
const SKIP: [&str; 15] = [
    "id",
    "name",
    "parent",
    "children",
    "rect",
    "instance",
    "tokens",
    "text_style_ref",
    "effect_style",
    "mode",
    "component",
    "text",
    "subpaths",
    "a",
    "b",
];

/// One layer's values as `path=value`.
fn values(n: &Node) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(Value::Object(m)) = serde_json::to_value(n) else {
        return out;
    };
    for (k, v) in &m {
        // Connector points and bindings; a star's `points` is a count and stays.
        let geometry = matches!(k.as_str(), "points" | "start" | "end") && !v.is_number();
        if !SKIP.contains(&k.as_str()) && !geometry {
            flatten(k, v, &mut out);
        }
    }
    out
}

fn flatten(path: &str, v: &Value, out: &mut Vec<String>) {
    // Image hashes differ per avatar; rich-text runs and seeds follow the text.
    if path.ends_with(".asset") || path == "text_style.spans" || path.ends_with(".seed") {
        return;
    }
    match v {
        Value::Object(m) => {
            for (k, v) in m {
                flatten(&format!("{path}.{k}"), v, out);
            }
        }
        Value::Array(a) => {
            for (i, v) in a.iter().enumerate() {
                flatten(&format!("{path}.{i}"), v, out);
            }
        }
        Value::Number(n) => {
            let x = n.as_f64().unwrap_or(0.0);
            out.push(format!("{path}={}", (x * 100.0).round() / 100.0));
        }
        v => out.push(format!("{path}={v}")),
    }
}

fn eligible(n: &Node) -> bool {
    n.instance.is_none() && n.is_container() && !n.children.is_empty()
}

/// Hints for the layers write_html built (`made`, the new top-level layers).
pub(super) fn find(doc: &Document, tokens: &TokenSet, made: &[NodeId]) -> Vec<Hint> {
    let systems: Vec<(&str, Tree)> = (tokens.components().iter())
        .filter_map(|c| {
            let m = c.main()?;
            eligible(c.doc.get(m)?).then(|| (c.id.as_str(), Tree::of(&c.doc, m)))
        })
        .filter(|(_, t)| t.own.len() >= MIN_FEATURES)
        .collect();
    let mut out = Vec::new();
    walk(doc, made, &systems, &mut out);
    out
}

fn walk(doc: &Document, siblings: &[NodeId], systems: &[(&str, Tree)], out: &mut Vec<Hint>) {
    let mut matched: Vec<(String, Vec<NodeId>)> = Vec::new();
    let mut groups: Vec<(Tree, Vec<NodeId>)> = Vec::new();
    for id in siblings {
        let Some(n) = doc.get(*id).filter(|n| eligible(n)) else {
            continue;
        };
        let t = Tree::of(doc, *id);
        let best = (systems.iter())
            .filter(|(_, s)| s.shape == t.shape)
            .map(|(c, s)| (*c, t.similarity(s)))
            .filter(|(_, x)| *x >= MIN_SIMILARITY)
            .max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((c, _)) = best {
            match matched.iter_mut().find(|(m, _)| m == c) {
                Some((_, ids)) => ids.push(n.id),
                None => matched.push((c.to_string(), vec![n.id])),
            }
            continue;
        }
        match (groups.iter_mut()).find(|(g, _)| g.shape == t.shape && g.values == t.values) {
            Some((_, ids)) => ids.push(n.id),
            None => groups.push((t, vec![n.id])),
        }
    }
    out.extend(matched.into_iter().map(|(c, ids)| Hint::System(ids, c)));
    for (_, ids) in groups {
        if ids.len() >= MIN_REPEATS {
            // One component covers the rest, so look inside the first copy only.
            let first = doc.get(ids[0]).map(|n| n.children.clone());
            out.push(Hint::Repeated(ids));
            walk(doc, &first.unwrap_or_default(), systems, out);
        } else {
            for id in ids {
                let kids = doc.get(id).map(|n| n.children.clone()).unwrap_or_default();
                walk(doc, &kids, systems, out);
            }
        }
    }
}

/// The hints as the result lists them. `local` says whether a name finds one of the file's
/// own components, which write_html picks first; `key` gives a node's id for the agent.
pub(super) fn to_json(
    hints: &[Hint],
    tokens: &TokenSet,
    local: impl Fn(&str) -> bool,
    key: impl Fn(NodeId) -> String,
) -> Value {
    let list = |ids: &[NodeId]| ids.iter().map(|id| key(*id)).collect::<Vec<_>>();
    let v: Vec<Value> = (hints.iter())
        .filter_map(|h| match h {
            Hint::Repeated(ids) => Some(json!({
                "nodeIds": list(ids),
                "hint": format!(
                    "These {} layers share one structure and style. Make one a component with \
                     create_component({{nodeIds: [\"{}\"], name}}), then replace the others \
                     with <{INSTANCE_TAG} component=\"Name\"/> so they stay in sync.",
                    ids.len(),
                    key(ids[0])
                ),
            })),
            Hint::System(ids, id) => {
                let c = tokens.component(id)?;
                let system = tokens.system(&c.system)?;
                let name = format!("{}/{}", system.name, c.name);
                // The first key write_html resolves to this component, as it tries the
                // file's own components first. A key that needs escaping is skipped.
                let place = [name.clone(), c.id.clone()].into_iter().find(|k| {
                    !k.contains(['"', '&', '<'])
                        && !local(k)
                        && tokens.find_component(k).is_some_and(|f| f.id == c.id)
                });
                let how = match place {
                    Some(k) => format!("Place <{INSTANCE_TAG} component=\"{k}\"/> instead"),
                    None => "Place the component instead".to_string(),
                };
                let what = match ids.len() {
                    1 => "This layer closely matches".to_string(),
                    n => format!("These {n} layers closely match"),
                };
                Some(json!({
                    "nodeIds": list(ids),
                    "component": name,
                    "hint": format!(
                        "{what} {name} from the {} design system. {how} so it updates \
                         with the system.",
                        system.name
                    ),
                }))
            }
        })
        .collect();
    Value::Array(v)
}
