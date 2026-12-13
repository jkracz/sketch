//! Component tools preserve the user's page and selection.

use super::{
    Args, INSTANCE_TAG, ToolResult, mark_override, node, node_key, node_mut, page_arg, resolve,
    resolve_all, text,
};
use crate::editor::Editor;
use crate::editor::structure::{Source, swap_main};
use crate::history::Tx;
use crate::mcp::html::{Element, Html};
use crate::model::components::{
    RESERVED_PROPS, check_prop_name, layer_props, parse_bool, pick_from, variant_label,
    variant_props,
};
use crate::model::revisions::{Author, snapshot};
use crate::model::{Document, LinkedComponent, Node, NodeId, PropDef, PropKind};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

const MAX_LISTED: usize = 200;

fn with_selection<R>(
    ed: &mut Editor,
    page: usize,
    ids: Vec<NodeId>,
    f: impl FnOnce(&mut Editor) -> R,
) -> R {
    ed.with_page(page, |ed| {
        let saved = std::mem::replace(&mut ed.selection, ids);
        let r = f(ed);
        ed.selection = saved;
        let doc = &ed.doc;
        ed.selection.retain(|s| doc.get(*s).is_some());
        r
    })
}

fn by_page(ed: &Editor, keys: &[String], def: usize) -> Result<Vec<(usize, Vec<NodeId>)>, String> {
    let mut out: Vec<(usize, Vec<NodeId>)> = Vec::new();
    for k in keys {
        let (p, id) = resolve(ed, k, def)?;
        match out.iter_mut().find(|(q, _)| *q == p) {
            Some((_, l)) if !l.contains(&id) => l.push(id),
            Some(_) => {}
            None => out.push((p, vec![id])),
        }
    }
    Ok(out)
}

fn linked_node(ed: &Editor, page: usize, n: &Node) -> Option<(usize, NodeId)> {
    let l = n.instance.as_ref()?;
    if l.component.is_some() {
        return None;
    }
    let mp = match &l.page {
        None => page,
        Some(id) => ed.pages.iter().position(|p| p.id == *id)?,
    };
    ed.page_doc(mp).get(l.main).map(|m| (mp, m.id))
}

// Instance roots link to main components; child layers link to ordinary nodes.
fn is_root(ed: &Editor, page: usize, n: &Node) -> bool {
    let Some(l) = &n.instance else { return false };
    match &l.component {
        Some(c) => ed
            .tokens
            .component(c)
            .is_some_and(|c| c.doc.get(l.main).is_some_and(|m| m.component)),
        None => linked_node(ed, page, n)
            .is_some_and(|(mp, m)| ed.page_doc(mp).get(m).is_some_and(|m| m.component)),
    }
}

fn root_of(ed: &Editor, page: usize, id: NodeId) -> Option<NodeId> {
    let doc = ed.page_doc(page);
    std::iter::once(id)
        .chain(doc.ancestors(id))
        .find(|a| doc.get(*a).is_some_and(|n| is_root(ed, page, n)))
}

pub(super) fn describe(ed: &Editor, page: usize, id: NodeId, v: &mut Value) {
    let doc = ed.page_doc(page);
    let n = doc.get(id).expect("caller passes an existing node");
    if n.component {
        v["instanceCount"] = json!(instance_count(ed, page, id));
        v["revisionCount"] = json!(ed.revisions(page, id).len());
    }
    if is_root(ed, page, n) {
        if let Some((mp, m)) = linked_node(ed, page, n) {
            v["instanceOf"] = json!(
                ed.page_doc(mp)
                    .get(m)
                    .expect("linked_node checks the main exists")
                    .name
            );
            v["mainComponentId"] = json!(node_key(ed, mp, m));
        }
    } else if n.instance.is_some()
        && let Some(r) = root_of(ed, page, id)
    {
        v["instanceRootId"] = json!(node_key(ed, page, r));
    }
    if let Some(l) = n.instance.as_ref().filter(|l| !l.overrides.is_empty()) {
        v["overrides"] = json!(l.overrides);
    }
    if n.component {
        let r = MainRef::local(ed, page, id);
        let defs = r.defs(ed, r.current);
        if !defs.is_empty() {
            v["properties"] = defs_json(&defs);
        }
        if !n.variant.is_empty() {
            v["variant"] = json!(n.variant);
        }
    } else if let Some(vals) = instance_props(ed, page, id) {
        v["properties"] = vals;
    }
}

// ------------------------------------------------------------------------------ properties

/// One main of a variant set, on a page of this file or in a design system.
#[derive(Clone, Copy)]
enum Member<'a> {
    Page(usize, NodeId),
    System(&'a LinkedComponent),
}

impl<'a> Member<'a> {
    fn doc_main(self, ed: &'a Editor) -> (&'a Document, NodeId) {
        match self {
            Member::Page(p, m) => (ed.page_doc(p), m),
            Member::System(c) => (
                &c.doc,
                c.main().expect("design system components have a main"),
            ),
        }
    }

    fn node(self, ed: &'a Editor) -> &'a Node {
        let (doc, m) = self.doc_main(ed);
        doc.get(m).expect("members are existing mains")
    }
}

/// The main an instance follows, or a main itself, with the variants of its set.
struct MainRef<'a> {
    name: String,
    /// Default first.
    set: Vec<Member<'a>>,
    current: usize,
}

impl<'a> MainRef<'a> {
    fn local(ed: &'a Editor, page: usize, main: NodeId) -> MainRef<'a> {
        let set = local_set(ed, (page, main));
        let current = (set.iter()).position(|m| *m == (page, main)).unwrap_or(0);
        MainRef {
            name: (ed.page_doc(page).get(main)).map_or(String::new(), |m| m.name.clone()),
            set: set.into_iter().map(|(p, m)| Member::Page(p, m)).collect(),
            current,
        }
    }

    fn of_system(ed: &'a Editor, c: &'a LinkedComponent) -> Option<MainRef<'a>> {
        c.main().and_then(|m| c.doc.get(m))?;
        let set = ed.tokens.variants(c);
        let current = set.iter().position(|o| o.id == c.id).unwrap_or(0);
        Some(MainRef {
            name: (ed.tokens.system(&c.system))
                .map_or_else(|| c.name.clone(), |s| format!("{}/{}", s.name, c.name)),
            set: set.into_iter().map(Member::System).collect(),
            current,
        })
    }

    /// For an instance root.
    fn of(ed: &'a Editor, page: usize, n: &Node) -> Option<MainRef<'a>> {
        let l = n.instance.as_ref()?;
        match &l.component {
            Some(c) => MainRef::of_system(ed, ed.tokens.component(c)?),
            None => {
                let (mp, m) = linked_node(ed, page, n)?;
                Some(MainRef::local(ed, mp, m))
            }
        }
    }

    fn values(&self, ed: &'a Editor) -> Vec<&'a BTreeMap<String, String>> {
        self.set.iter().map(|m| &m.node(ed).variant).collect()
    }

    /// Variant properties, then the text and boolean ones of variant `i`'s layers.
    fn defs(&self, ed: &'a Editor, i: usize) -> Vec<PropDef> {
        let mut defs = variant_props(&self.values(ed));
        defs.extend(main_layer_props(ed, self.set[i]));
        defs
    }
}

fn main_layer_props(ed: &Editor, m: Member) -> Vec<PropDef> {
    let (doc, main) = m.doc_main(ed);
    layer_props(doc.subtree(main).iter().filter_map(|id| doc.get(*id)))
}

fn same(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// The mains of `m`'s variant set, default (first made) first; just `m` outside a set.
fn local_set(ed: &Editor, m: (usize, NodeId)) -> Vec<(usize, NodeId)> {
    let Some(n) = ed.page_doc(m.0).get(m.1) else {
        return vec![m];
    };
    if n.variant.is_empty() {
        return vec![m];
    }
    let mut set: Vec<(usize, NodeId)> = (mains(ed).into_iter())
        .filter(|(p, id)| {
            (ed.page_doc(*p).get(*id))
                .is_some_and(|o| same(&o.name, &n.name) && !o.variant.is_empty())
        })
        .collect();
    set.sort_by_key(|(p, id)| (id.0, *p));
    set
}

pub(super) fn defs_json(defs: &[PropDef]) -> Value {
    json!(
        (defs.iter())
            .map(|d| {
                let mut v = json!({"name": d.name, "type": d.kind.label()});
                v["default"] = match d.kind {
                    PropKind::Boolean => json!(d.default == "true"),
                    _ => json!(d.default),
                };
                if d.kind == PropKind::Variant {
                    v["options"] = json!(d.options);
                }
                v
            })
            .collect::<Vec<_>>()
    )
}

/// `label (text), icon (boolean), variant (primary | secondary)`.
pub(super) fn defs_summary(defs: &[PropDef]) -> String {
    if defs.is_empty() {
        return "It has no properties.".into();
    }
    let list: Vec<String> = (defs.iter())
        .map(|d| match d.kind {
            PropKind::Variant => format!("{} ({})", d.name, d.options.join(" | ")),
            k => format!("{} ({})", d.name, k.label()),
        })
        .collect();
    format!("Its properties: {}.", list.join(", "))
}

/// Every name in `want` is a property, and booleans get boolean values.
fn check_props(name: &str, defs: &[PropDef], want: &[(String, String)]) -> Result<(), String> {
    for (k, v) in want {
        match defs.iter().find(|d| same(&d.name, k)) {
            None => {
                return Err(format!(
                    "{name} has no property `{k}`. {}",
                    defs_summary(defs)
                ));
            }
            Some(d) if d.kind == PropKind::Boolean && parse_bool(v).is_none() => {
                return Err(format!(
                    "{name}: `{}` is a boolean, so pass true or false, not `{v}`",
                    d.name
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

/// A value for a double-quoted attribute in write_html.
pub(super) fn attr_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
}

/// The attributes of an instance element that set properties.
pub(super) fn prop_attrs(el: &Element) -> Vec<(String, String)> {
    (el.attrs.iter())
        .filter(|(k, _)| {
            let k = k.to_ascii_lowercase();
            !RESERVED_PROPS.contains(&k.as_str())
                && !k.starts_with("data-")
                && !k.starts_with("aria-")
        })
        .cloned()
        .collect()
}

fn instance_key(el: &Element) -> String {
    let mut want = prop_attrs(el);
    want.sort();
    format!(
        "{}\u{1f}{want:?}",
        el.attr("component").unwrap_or("").trim()
    )
}

/// Set text and boolean properties on instance `root`. `defs` are its main's layer
/// properties; names that aren't one, such as variant names, are skipped.
pub(super) fn apply_props(
    tx: &mut Tx,
    root: NodeId,
    defs: &[PropDef],
    want: &[(String, String)],
) -> Result<(), String> {
    for (k, v) in want {
        let Some(d) = defs
            .iter()
            .find(|d| same(&d.name, k) && d.kind != PropKind::Variant)
        else {
            continue;
        };
        let layers: Vec<NodeId> = (bound_layers(tx.doc(), root, d).into_iter())
            .map(|n| n.id)
            .collect();
        for id in layers {
            match d.kind {
                PropKind::Text => super::set_text(tx, id, v)?,
                _ => {
                    let on = parse_bool(v)
                        .ok_or_else(|| format!("`{}` takes true or false, not `{v}`", d.name))?;
                    let n = node_mut(tx, id)?;
                    n.visible = on;
                    mark_override(n, "visible");
                }
            }
        }
    }
    Ok(())
}

/// The layers of instance `root` that property `d` sets: those that follow `d`'s layers in
/// the root's own main, not a same-numbered layer of another component placed inside it.
fn bound_layers<'a>(doc: &'a Document, root: NodeId, d: &PropDef) -> Vec<&'a Node> {
    let source = |n: &Node| (n.instance.as_ref()).map(|l| (l.page.clone(), l.component.clone()));
    let Some(own) = doc.get(root).and_then(source) else {
        return Vec::new();
    };
    (doc.subtree(root).into_iter())
        .filter_map(|id| doc.get(id))
        .filter(|n| {
            (n.instance.as_ref()).is_some_and(|l| d.layers.contains(&l.main))
                && source(n).as_ref() == Some(&own)
        })
        .collect()
}

/// An instance root's property values, by name.
pub(super) fn instance_props(ed: &Editor, page: usize, id: NodeId) -> Option<Value> {
    let doc = ed.page_doc(page);
    let n = doc.get(id)?;
    if !is_root(ed, page, n) {
        return None;
    }
    let r = MainRef::of(ed, page, n)?;
    let defs = r.defs(ed, r.current);
    if defs.is_empty() {
        return None;
    }
    let current = r.set[r.current].node(ed);
    let layer = |d: &PropDef| bound_layers(doc, id, d).into_iter().next();
    let mut out = Map::new();
    for d in &defs {
        let v = match d.kind {
            PropKind::Variant => (current.variant.iter())
                .find(|(k, _)| same(k, &d.name))
                .map(|(_, v)| json!(v)),
            PropKind::Text => layer(d).and_then(|l| l.kind.text()).map(|t| json!(t)),
            PropKind::Boolean => layer(d).map(|l| json!(l.visible)),
        };
        if let Some(v) = v {
            out.insert(d.name.clone(), v);
        }
    }
    Some(Value::Object(out))
}

pub(super) fn main_name(ed: &Editor, page: usize, n: &Node) -> Option<String> {
    let (mp, m) = linked_node(ed, page, n)?;
    let m = ed.page_doc(mp).get(m)?;
    m.component.then(|| m.name.clone())
}

fn instance_count(ed: &Editor, page: usize, main: NodeId) -> usize {
    (0..ed.pages.len())
        .map(|p| {
            ed.page_doc(p)
                .nodes
                .values()
                .filter(|n| linked_node(ed, p, n) == Some((page, main)))
                .count()
        })
        .sum()
}

pub(super) fn list(ed: &Editor) -> Value {
    let all = mains(ed);
    let listed: Vec<Value> = all
        .iter()
        .take(MAX_LISTED)
        .map(|(p, id)| {
            let n = ed
                .page_doc(*p)
                .get(*id)
                .expect("mains lists existing nodes");
            let mut v = json!({
                "id": node_key(ed, *p, *id), "name": n.name, "pageId": ed.pages[*p].id,
                "width": super::r2(n.rect.w), "height": super::r2(n.rect.h),
            });
            if !n.variant.is_empty() {
                v["variant"] = json!(n.variant);
            }
            let defs = main_layer_props(ed, Member::Page(*p, *id));
            if !defs.is_empty() {
                v["properties"] = defs_json(&defs);
            }
            v
        })
        .collect();
    if all.len() > MAX_LISTED {
        json!({"total": all.len(), "first": listed})
    } else {
        json!(listed)
    }
}

fn mains(ed: &Editor) -> Vec<(usize, NodeId)> {
    let mut out = Vec::new();
    for p in 0..ed.pages.len() {
        let doc = ed.page_doc(p);
        let mut here: Vec<&Node> = doc.nodes.values().filter(|n| n.component).collect();
        here.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then(a.id.0.cmp(&b.id.0))
        });
        out.extend(here.into_iter().map(|n| (p, n.id)));
    }
    out
}

/// Accepts node ids or case-insensitive names; duplicate names return an error unless every
/// main of that name is a variant, and then `want` picks one.
pub(super) fn find_main(
    ed: &Editor,
    key: &str,
    want: &[(String, String)],
) -> Result<Option<(usize, NodeId)>, String> {
    let key = key.trim();
    let mut set = Vec::new();
    // An id names one variant; a name, the set.
    let mut current = None;
    if key.contains(':')
        && let Ok((p, id)) = resolve(ed, key, ed.active_page)
        && ed.page_doc(p).get(id).is_some_and(|n| n.component)
    {
        set = local_set(ed, (p, id));
        current = set.iter().position(|m| *m == (p, id));
    }
    if set.is_empty() {
        let named: Vec<(usize, NodeId)> = mains(ed)
            .into_iter()
            .filter(|(p, id)| (ed.page_doc(*p).get(*id)).is_some_and(|n| same(&n.name, key)))
            .collect();
        let variant = |(p, id): &(usize, NodeId)| {
            (ed.page_doc(*p).get(*id)).is_some_and(|n| !n.variant.is_empty())
        };
        set = match named[..] {
            [] => return Ok(None),
            [one] => vec![one],
            _ if named.iter().all(variant) => local_set(ed, named[0]),
            _ => {
                return Err(format!(
                    "{} components are named `{key}`: {}. Pass the main's id as \
                     component=\"…\", rename one with rename_nodes, or give each a variant \
                     with create_component.",
                    named.len(),
                    named
                        .iter()
                        .map(|(p, id)| format!(
                            "{} on page {}",
                            node_key(ed, *p, *id),
                            ed.pages[*p].name
                        ))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        };
    }
    let values: Vec<&BTreeMap<String, String>> = (set.iter())
        .map(|(p, id)| &ed.page_doc(*p).get(*id).expect("mains exist").variant)
        .collect();
    let i =
        pick_from(&values, current, want).map_err(|e| format!("{INSTANCE_TAG} `{key}`: {e}"))?;
    Ok(Some(set[i]))
}

/// Resolves mains before the edit so write_html can read other pages.
#[derive(Default)]
pub(super) struct LocalMains {
    by_key: HashMap<String, (Option<String>, NodeId)>,
    docs: HashMap<String, Document>,
}

impl LocalMains {
    /// Rejects self-nesting and replacement that would delete a referenced main.
    pub(super) fn resolve(
        ed: &Editor,
        tree: &[Html],
        page: usize,
        target: Option<NodeId>,
        replace: bool,
    ) -> Result<LocalMains, String> {
        let mut els = Vec::new();
        wanted(tree, &mut els);
        let mut out = LocalMains::default();
        if els.is_empty() {
            return Ok(out);
        }
        let doc = ed.page_doc(page);
        let around: HashSet<(usize, NodeId)> = target
            .into_iter()
            .flat_map(|t| std::iter::once(t).chain(doc.ancestors(t)))
            .filter(|a| doc.get(*a).is_some_and(|n| n.component))
            .map(|a| (page, a))
            .collect();
        for el in els {
            let k = instance_key(el);
            if out.by_key.contains_key(&k) {
                continue;
            }
            let key = el.attr("component").unwrap_or("").trim();
            let want = prop_attrs(el);
            let Some((mp, main)) = find_main(ed, key, &want)? else {
                // A design system's component, or none: `instance_el` warns about that.
                if let Some(c) = (ed.tokens.find_variant(key, &want))
                    .map_err(|e| format!("{INSTANCE_TAG} {e}"))?
                    && let Some(r) = MainRef::of_system(ed, c)
                {
                    check_props(&r.name, &r.defs(ed, r.current), &want)
                        .map_err(|e| format!("{INSTANCE_TAG} {e}"))?;
                }
                continue;
            };
            let r = MainRef::local(ed, mp, main);
            check_props(key, &r.defs(ed, r.current), &want)
                .map_err(|e| format!("{INSTANCE_TAG} {e}"))?;
            if let Some(t) = target.filter(|_| replace && mp == page)
                && (t == main || doc.is_ancestor(t, main))
            {
                return Err(format!(
                    "{INSTANCE_TAG} `{key}`: the main component is inside the node being \
                     replaced. Replace a node that doesn't hold it."
                ));
            }
            if holds_any(
                ed,
                (mp, main),
                &around,
                &HashMap::new(),
                &mut HashSet::new(),
            ) {
                return Err(format!(
                    "{INSTANCE_TAG} `{key}`: a component can't hold an instance of itself. \
                     Place it outside the main component."
                ));
            }
            let page_id = (mp != page).then(|| ed.pages[mp].id.clone());
            if let Some(id) = &page_id {
                out.docs
                    .entry(id.clone())
                    .or_insert_with(|| ed.page_doc(mp).clone());
            }
            out.by_key.insert(k, (page_id, main));
        }
        Ok(out)
    }

    pub(super) fn get(&self, el: &Element) -> Option<(Source<'_>, NodeId)> {
        let (page, main) = self.by_key.get(&instance_key(el))?;
        let src = Source {
            doc: page.as_ref().and_then(|p| self.docs.get(p)),
            page: page.as_deref(),
            component: None,
        };
        Some((src, *main))
    }
}

fn wanted<'a>(nodes: &'a [Html], out: &mut Vec<&'a Element>) {
    for n in nodes {
        if let Html::Element(el) = n {
            match el.attr("component") {
                Some(_) if el.tag == INSTANCE_TAG => out.push(el),
                _ => wanted(&el.children, out),
            }
        }
    }
}

/// Whether main `m` holds, at any depth, an instance of a main in `set`. `swaps` gives
/// instances (page, id) the main they are about to follow.
fn holds_any(
    ed: &Editor,
    m: (usize, NodeId),
    set: &HashSet<(usize, NodeId)>,
    swaps: &HashMap<(usize, NodeId), (usize, NodeId)>,
    seen: &mut HashSet<(usize, NodeId)>,
) -> bool {
    if set.contains(&m) {
        return true;
    }
    if !seen.insert(m) {
        return false;
    }
    let doc = ed.page_doc(m.0);
    doc.subtree(m.1).into_iter().any(|id| {
        let n = doc.get(id).expect("subtree lists existing nodes");
        id != m.1
            && is_root(ed, m.0, n)
            && (swaps.get(&(m.0, id)).copied())
                .or_else(|| linked_node(ed, m.0, n))
                .is_some_and(|inner| holds_any(ed, inner, set, swaps, seen))
    })
}

pub(super) fn create_component(ed: &mut Editor, a: &Args) -> ToolResult {
    let (page, ids) = resolve_all(ed, &a.strs("nodeIds")?, page_arg(ed, a)?)?;
    if ids.is_empty() {
        return Err("nodeIds is empty: pass the layers to make into a component".into());
    }
    for id in &ids {
        let n = node(ed.page_doc(page), *id)?;
        if n.instance.is_some() && !is_root(ed, page, n) {
            let root = root_of(ed, page, *id).map_or(String::new(), |r| node_key(ed, page, r));
            return Err(format!(
                "`{}` is a layer inside instance {root}. Detach the instance with \
                 detach_instances first, or make a component from the whole instance.",
                node_key(ed, page, *id)
            ));
        }
    }
    let edits = prop_edits(ed, a, page, &ids)?;
    let already = match ids[..] {
        [id] => ed.page_doc(page).get(id).is_some_and(|n| n.component),
        _ => false,
    };
    let name = a.str("name");
    let made = with_selection(ed, page, ids.clone(), |ed| {
        let made = ed.create_component_named(name);
        (made, ed.status.clone())
    });
    let id = match made {
        (Some(id), _) => id,
        (None, status) if !status.is_empty() => return Err(status),
        (None, _) => return Err("those layers can't make a component".into()),
    };
    let warning = match edits.is_empty() {
        true => None,
        false => apply_prop_edits(ed, page, id, edits),
    };
    let n = node(ed.page_doc(page), id)?;
    let mut v = json!({
        "componentId": node_key(ed, page, id),
        "name": n.name,
        "pageId": ed.pages[page].id,
        "wrapped": !ids.contains(&id),
    });
    if already {
        v["alreadyComponent"] = json!(true);
    }
    if !n.variant.is_empty() {
        v["variant"] = json!(n.variant);
    }
    let r = MainRef::local(ed, page, id);
    let defs = r.defs(ed, r.current);
    if !defs.is_empty() {
        v["properties"] = defs_json(&defs);
    }
    if let Some(w) = warning {
        v["warning"] = json!(w);
    }
    let example: String = (defs.iter())
        .map(|d| match d.kind {
            PropKind::Variant => {
                let own = (n.variant.iter()).find(|(k, _)| same(k, &d.name));
                let v = own.map_or(&d.default, |(_, v)| v);
                format!(" {}=\"{}\"", d.name, attr_escape(v))
            }
            PropKind::Text => format!(" {}=\"…\"", d.name),
            PropKind::Boolean => format!(" {}=\"{}\"", d.name, d.default != "true"),
        })
        .collect();
    v["next"] = json!(format!(
        "Place instances with <{INSTANCE_TAG} component=\"{}\"{example}/> in write_html.",
        attr_escape(&n.name)
    ));
    text(v)
}

pub(super) fn detach_instances(ed: &mut Editor, a: &Args) -> ToolResult {
    let groups = by_page(ed, &a.strs("nodeIds")?, page_arg(ed, a)?)?;
    let mut detached = Vec::new();
    let mut skipped = Vec::new();
    for (page, ids) in groups {
        let mut roots = Vec::new();
        for id in ids {
            let n = node(ed.page_doc(page), id)?;
            if is_root(ed, page, n) {
                roots.push(id);
                continue;
            }
            let reason = match root_of(ed, page, id) {
                Some(r) => format!(
                    "a layer inside instance {}; detach that instead",
                    node_key(ed, page, r)
                ),
                None => "not an instance".into(),
            };
            skipped.push(json!({"id": node_key(ed, page, id), "reason": reason}));
        }
        if roots.is_empty() {
            continue;
        }
        with_selection(ed, page, roots.clone(), Editor::detach_instance);
        detached.extend(roots.iter().map(|r| node_key(ed, page, *r)));
    }
    if detached.is_empty() {
        return Err(format!(
            "nothing detached: {}",
            serde_json::to_string(&skipped).unwrap_or_default()
        ));
    }
    let mut v = json!({"detached": detached});
    if !skipped.is_empty() {
        v["skipped"] = json!(skipped);
    }
    text(v)
}

pub(super) fn reset_overrides(ed: &mut Editor, a: &Args) -> ToolResult {
    let groups = by_page(ed, &a.strs("nodeIds")?, page_arg(ed, a)?)?;
    let mut reset = Vec::new();
    let mut skipped = Vec::new();
    for (page, ids) in groups {
        let mut todo = Vec::new();
        for id in ids {
            let doc = ed.page_doc(page);
            if root_of(ed, page, id).is_none() {
                skipped.push(json!({"id": node_key(ed, page, id), "reason": "not in an instance"}));
                continue;
            }
            let mut cleared: Vec<String> = Vec::new();
            for s in doc.subtree(id) {
                for o in (doc.get(s).and_then(|n| n.instance.as_ref()))
                    .map_or(&[][..], |l| &l.overrides[..])
                {
                    if !cleared.contains(o) {
                        cleared.push(o.clone());
                    }
                }
            }
            reset.push(json!({"id": node_key(ed, page, id), "cleared": cleared}));
            todo.push(id);
        }
        if !todo.is_empty() {
            with_selection(ed, page, todo, Editor::reset_overrides);
        }
    }
    if reset.is_empty() {
        return Err(format!(
            "nothing reset: {}",
            serde_json::to_string(&skipped).unwrap_or_default()
        ));
    }
    let mut v = json!({"reset": reset});
    if !skipped.is_empty() {
        v["skipped"] = json!(skipped);
    }
    text(v)
}

/// A property value from JSON: a string, number or boolean.
fn prop_value(k: &str, v: &Value) -> Result<String, String> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Bool(b) => Ok(b.to_string()),
        Value::Number(n) => Ok(n.to_string()),
        _ => Err(format!("property `{k}` takes a string, number or boolean")),
    }
}

/// The main an instance moves to.
enum SwapTo {
    Here(NodeId),
    Page(String, Document, NodeId),
    System(LinkedComponent),
}

struct Plan {
    root: NodeId,
    swap: Option<SwapTo>,
    defs: Vec<PropDef>,
    apply: Vec<(String, String)>,
}

pub(super) fn set_instance_properties(ed: &mut Editor, a: &Args) -> ToolResult {
    let props = (a.get("properties").and_then(Value::as_object))
        .ok_or("missing required object argument `properties`, e.g. {\"label\": \"Save\"}")?;
    let want: Vec<(String, String)> = (props.iter())
        .map(|(k, v)| Ok((k.clone(), prop_value(k, v)?)))
        .collect::<Result<_, String>>()?;
    if want.is_empty() {
        return Err("properties is empty: pass the values to set by name".into());
    }
    let groups = by_page(ed, &a.strs("nodeIds")?, page_arg(ed, a)?)?;
    // Check every instance before changing any.
    let mut plans: Vec<(usize, Vec<Plan>)> = Vec::new();
    let mut swaps: HashMap<(usize, NodeId), (usize, NodeId)> = HashMap::new();
    let mut swapped: HashSet<(usize, NodeId)> = HashSet::new();
    for (page, ids) in groups {
        let mut here = Vec::new();
        for id in ids {
            let key = node_key(ed, page, id);
            let n = node(ed.page_doc(page), id)?;
            if !is_root(ed, page, n) {
                return Err(match root_of(ed, page, id) {
                    Some(r) => format!(
                        "`{key}` is a layer inside instance {}; pass the instance",
                        node_key(ed, page, r)
                    ),
                    None => format!("`{key}` isn't an instance"),
                });
            }
            let r = MainRef::of(ed, page, n).ok_or_else(|| format!("`{key}`'s main is gone"))?;
            let values = r.values(ed);
            // Variant names left out keep this instance's values.
            let i = pick_from(&values, Some(r.current), &want)
                .map_err(|e| format!("{}: {e}", r.name))?;
            let defs = r.defs(ed, i);
            check_props(&r.name, &defs, &want)?;
            let mut apply = Vec::new();
            if i != r.current {
                // Text and booleans this instance set carry over to the new variant.
                let doc = ed.page_doc(page);
                for d in r.defs(ed, r.current) {
                    let key = match d.kind {
                        PropKind::Text => "text",
                        PropKind::Boolean => "visible",
                        PropKind::Variant => continue,
                    };
                    if want.iter().any(|(w, _)| same(w, &d.name))
                        || !defs
                            .iter()
                            .any(|n| same(&n.name, &d.name) && n.kind == d.kind)
                    {
                        continue;
                    }
                    let set = (bound_layers(doc, id, &d).into_iter()).find(|s| {
                        (s.instance.as_ref()).is_some_and(|l| l.overrides.iter().any(|o| o == key))
                    });
                    let value = set.and_then(|s| match d.kind {
                        PropKind::Text => s.kind.text().cloned(),
                        _ => Some(s.visible.to_string()),
                    });
                    if let Some(v) = value {
                        apply.push((d.name.clone(), v));
                    }
                }
            }
            apply.extend(want.iter().cloned());
            let swap = (i != r.current).then(|| match r.set[i] {
                Member::Page(p, m) if p == page => SwapTo::Here(m),
                Member::Page(p, m) => {
                    SwapTo::Page(ed.pages[p].id.clone(), ed.page_doc(p).clone(), m)
                }
                Member::System(c) => SwapTo::System(c.clone()),
            });
            if i != r.current {
                swapped.insert((page, id));
            }
            if let (true, Member::Page(p, m)) = (i != r.current, r.set[i]) {
                swaps.insert((page, id), (p, m));
            }
            let defs = defs
                .into_iter()
                .filter(|d| d.kind != PropKind::Variant)
                .collect();
            here.push(Plan {
                root: id,
                swap,
                defs,
                apply,
            });
        }
        plans.push((page, here));
    }
    // A swap rebuilds its instance's layers, so it can't share a call with one inside it.
    for (page, here) in &plans {
        let doc = ed.page_doc(*page);
        for p in here {
            if let Some(a) =
                (doc.ancestors(p.root).into_iter()).find(|a| swapped.contains(&(*page, *a)))
            {
                return Err(format!(
                    "`{}` is inside `{}`, whose variant changes in this call. Set it in a \
                     second call.",
                    node_key(ed, *page, p.root),
                    node_key(ed, *page, a)
                ));
            }
        }
    }
    // Like write_html, a main can't come to hold an instance of itself, counting every swap.
    for (&(page, id), &to) in &swaps {
        let doc = ed.page_doc(page);
        let around: HashSet<(usize, NodeId)> = (doc.ancestors(id).into_iter())
            .filter(|a| doc.get(*a).is_some_and(|n| n.component))
            .map(|a| (page, a))
            .collect();
        if holds_any(ed, to, &around, &swaps, &mut HashSet::new()) {
            return Err(format!(
                "`{}` is inside a main that would come to hold an instance of itself",
                node_key(ed, page, id)
            ));
        }
    }
    let mut updated = Vec::new();
    for (page, here) in plans {
        ed.with_page(page, |ed| {
            ed.edit("Set properties", |tx| {
                for p in &here {
                    match &p.swap {
                        None => {}
                        Some(SwapTo::Here(m)) => swap_main(tx, Source::LOCAL, p.root, *m),
                        Some(SwapTo::Page(id, doc, m)) => {
                            let src = Source {
                                doc: Some(doc),
                                page: Some(id),
                                component: None,
                            };
                            swap_main(tx, src, p.root, *m);
                        }
                        Some(SwapTo::System(c)) => {
                            let src = Source {
                                doc: Some(&c.doc),
                                page: None,
                                component: Some(&c.id),
                            };
                            let m = c.main().expect("design system components have a main");
                            swap_main(tx, src, p.root, m);
                        }
                    }
                    apply_props(tx, p.root, &p.defs, &p.apply)?;
                }
                Ok::<(), String>(())
            })
        })?;
        for p in &here {
            let mut v = json!({"id": node_key(ed, page, p.root)});
            let n = node(ed.page_doc(page), p.root)?;
            if let Some(r) = MainRef::of(ed, page, n) {
                v["component"] = json!(r.name);
            }
            if let Some(vals) = instance_props(ed, page, p.root) {
                v["properties"] = vals;
            }
            updated.push(v);
        }
    }
    text(json!({"updated": updated}))
}

/// Layer bindings and variant values `create_component` sets, checked before it runs.
#[derive(Default)]
struct PropEdits {
    /// Layer, kind (text or boolean), and the property name or `None` to unbind.
    binds: Vec<(NodeId, PropKind, Option<String>)>,
    variant: Option<BTreeMap<String, String>>,
}

impl PropEdits {
    fn is_empty(&self) -> bool {
        self.binds.is_empty() && self.variant.is_none()
    }
}

/// A layer by id or name among `scope`.
fn scope_layer(ed: &Editor, page: usize, scope: &[NodeId], key: &str) -> Result<NodeId, String> {
    let doc = ed.page_doc(page);
    if key.contains(':')
        && let Ok((p, id)) = resolve(ed, key, page)
    {
        if p == page && scope.contains(&id) {
            return Ok(id);
        }
        return Err(format!("layer `{key}` isn't part of the component"));
    }
    let named: Vec<NodeId> = (scope.iter().copied())
        .filter(|id| doc.get(*id).is_some_and(|n| same(&n.name, key)))
        .collect();
    match named[..] {
        [id] => Ok(id),
        [] => {
            let names: Vec<String> = (scope.iter())
                .filter_map(|id| doc.get(*id))
                .take(20)
                .map(|n| format!("{} ({})", n.name, node_key(ed, page, n.id)))
                .collect();
            Err(format!(
                "no layer `{key}` in the component. Its layers: {}",
                names.join(", ")
            ))
        }
        _ => Err(format!(
            "{} layers are named `{key}`: {}. Pass the layer's id",
            named.len(),
            (named.iter())
                .map(|id| node_key(ed, page, *id))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn prop_edits(ed: &Editor, a: &Args, page: usize, ids: &[NodeId]) -> Result<PropEdits, String> {
    let doc = ed.page_doc(page);
    let scope: Vec<NodeId> = ids.iter().flat_map(|id| doc.subtree(*id)).collect();
    let mut out = PropEdits::default();
    if let Some(props) = a.get("properties") {
        let props = props
            .as_object()
            .ok_or("properties must be an object, e.g. {\"label\": {\"type\": \"text\", \"layer\": \"Label\"}}")?;
        for (name, spec) in props {
            check_prop_name(name)?;
            if spec.is_null() {
                for id in &scope {
                    let n = node(doc, *id)?;
                    if n.props.text.as_deref().is_some_and(|p| same(p, name)) {
                        out.binds.push((*id, PropKind::Text, None));
                    }
                    if n.props.visible.as_deref().is_some_and(|p| same(p, name)) {
                        out.binds.push((*id, PropKind::Boolean, None));
                    }
                }
                continue;
            }
            let spec = Args(spec.as_object().ok_or_else(|| {
                format!("property `{name}` takes {{\"type\": \"text\" or \"boolean\", \"layer\": \"…\"}}, or null to remove it")
            })?);
            let kind = match spec.req_str("type")? {
                "text" => PropKind::Text,
                "boolean" => PropKind::Boolean,
                t => {
                    return Err(format!(
                        "property `{name}`: type is \"text\" or \"boolean\", not `{t}`. Variants \
                         go in `variant`."
                    ));
                }
            };
            let layers = match spec.get("layer") {
                Some(Value::Array(_)) => spec.strs("layer")?,
                _ => vec![spec.req_str("layer")?.to_string()],
            };
            for l in layers {
                let id = scope_layer(ed, page, &scope, &l)
                    .map_err(|e| format!("property `{name}`: {e}"))?;
                let n = node(doc, id)?;
                if kind == PropKind::Text && n.kind.text().is_none() {
                    return Err(format!(
                        "property `{name}`: `{}` is a {}, and a text property needs a text layer",
                        n.name,
                        n.kind.type_name()
                    ));
                }
                let other = (out.binds.iter()).find(|(b, k, n)| {
                    *b == id && *k == kind && n.is_some() && n.as_deref() != Some(name)
                });
                if let Some((_, _, Some(o))) = other {
                    return Err(format!(
                        "`{}` can't be both `{o}` and `{name}`: a layer has one {} property",
                        n.name,
                        kind.label()
                    ));
                }
                out.binds.push((id, kind, Some(name.clone())));
            }
        }
    }
    // Removals first, so renaming a property in one call keeps its layer bound.
    out.binds.sort_by_key(|(_, _, name)| name.is_some());
    if let Some(v) = a.get("variant") {
        let v = v.as_object().ok_or(
            "variant must be an object, e.g. {\"variant\": \"primary\", \"state\": \"default\"}",
        )?;
        let mut map: BTreeMap<String, String> = BTreeMap::new();
        for (k, val) in v {
            check_prop_name(k)?;
            let val = prop_value(k, val)?.trim().to_string();
            if val.is_empty() {
                return Err(format!("variant `{k}` needs a value"));
            }
            if let Some(o) = map.keys().find(|o| same(o, k)) {
                return Err(format!("variant `{o}` and `{k}` are the same name"));
            }
            map.insert(k.clone(), val);
        }
        out.variant = Some(map);
    }
    // Names can't clash across kinds once these apply.
    let mut layers: Vec<Node> = (scope.iter())
        .filter_map(|id| doc.get(*id).cloned())
        .collect();
    for (id, kind, name) in &out.binds {
        if let Some(n) = layers.iter_mut().find(|n| n.id == *id) {
            match kind {
                PropKind::Text => n.props.text = name.clone(),
                _ => n.props.visible = name.clone(),
            }
        }
    }
    let defs = layer_props(&layers);
    let variant = match (&out.variant, ids) {
        (Some(v), _) => v.clone(),
        (None, [id]) => node(doc, *id)?.variant.clone(),
        _ => BTreeMap::new(),
    };
    // The other variants of the set this main joins, by its name after this call.
    let name = (a.str("name").filter(|n| !n.is_empty()))
        .or_else(|| match ids {
            [id] => doc.get(*id).map(|n| n.name.as_str()),
            _ => None,
        })
        .unwrap_or("");
    let others: Vec<(usize, NodeId)> = match variant.is_empty() {
        true => Vec::new(),
        false => (mains(ed).into_iter())
            .filter(|m| !(m.0 == page && ids.contains(&m.1)))
            .filter(|(p, id)| {
                (ed.page_doc(*p).get(*id))
                    .is_some_and(|n| same(&n.name, name) && !n.variant.is_empty())
            })
            .collect(),
    };
    for (p, id) in others {
        let theirs = main_layer_props(ed, Member::Page(p, id));
        let o = node(ed.page_doc(p), id)?;
        let clash = (variant.keys())
            .find(|k| theirs.iter().any(|d| same(&d.name, k)))
            .or_else(|| (o.variant.keys()).find(|k| defs.iter().any(|d| same(&d.name, k))));
        if let Some(k) = clash {
            return Err(format!(
                "`{k}` would name both a variant and a property of {name}; give them different \
                 names"
            ));
        }
    }
    for (i, d) in defs.iter().enumerate() {
        if defs[..i].iter().any(|o| same(&o.name, &d.name)) {
            return Err(format!(
                "`{}` names both a text and a boolean property; give them different names",
                d.name
            ));
        }
        if variant.keys().any(|k| same(k, &d.name)) {
            return Err(format!(
                "`{}` names both a variant and a {} property; give them different names",
                d.name,
                d.kind.label()
            ));
        }
    }
    Ok(out)
}

/// Set bindings and variant values on main `main`. Returns a warning when another main of
/// its name has the same variant values.
fn apply_prop_edits(ed: &mut Editor, page: usize, main: NodeId, e: PropEdits) -> Option<String> {
    ed.with_page(page, |ed| {
        ed.edit("Set component properties", |tx| {
            for (id, kind, name) in &e.binds {
                if let Some(n) = tx.node_mut(*id) {
                    match kind {
                        PropKind::Text => n.props.text = name.clone(),
                        _ => n.props.visible = name.clone(),
                    }
                }
            }
            if let Some(v) = &e.variant
                && let Some(n) = tx.node_mut(main)
            {
                n.variant = v.clone();
            }
        })
    });
    let n = ed.page_doc(page).get(main)?;
    if n.variant.is_empty() {
        return None;
    }
    let twin = local_set(ed, (page, main)).into_iter().find(|m| {
        *m != (page, main)
            && ed.page_doc(m.0).get(m.1).is_some_and(|o| {
                variant_label(&o.variant).eq_ignore_ascii_case(&variant_label(&n.variant))
            })
    })?;
    Some(format!(
        "{} is also `{}` with {}; give one other variant values",
        node_key(ed, twin.0, twin.1),
        n.name,
        variant_label(&n.variant)
    ))
}

// ------------------------------------------------------------------------------ revisions

/// The main component `nodeId` names, for the revision tools.
fn main_arg(ed: &Editor, a: &Args) -> Result<(usize, NodeId), String> {
    let key = a.req_str("nodeId")?;
    let (p, id) = resolve(ed, key, page_arg(ed, a)?)?;
    let n = node(ed.page_doc(p), id)?;
    if n.component {
        return Ok((p, id));
    }
    let hint = match linked_node(ed, p, n).filter(|_| is_root(ed, p, n)) {
        Some((mp, m)) => format!("; its main is `{}`", node_key(ed, mp, m)),
        None => String::new(),
    };
    Err(format!("`{key}` is not a main component{hint}"))
}

pub(super) fn component_revisions(ed: &Editor, a: &Args) -> ToolResult {
    let (p, m) = main_arg(ed, a)?;
    let doc = ed.page_doc(p);
    let now = crate::project::now_ms();
    let current = snapshot(m, |id| doc.get(id).cloned());
    let list: Vec<Value> = (ed.revisions(p, m).iter().rev())
        .map(|r| {
            let mut v = json!({
                "id": r.id,
                "time": r.time,
                "ago": crate::ui::home::relative_time(r.time, now),
                "summary": r.summary,
                "layers": r.nodes.len(),
                "current": current.as_ref() == Some(&r.nodes),
            });
            match &r.author {
                Author::User => v["author"] = json!("user"),
                Author::Agent(name) => {
                    v["author"] = json!("agent");
                    v["agent"] = json!(name);
                }
                Author::Unknown => v["author"] = json!("unknown"),
            }
            v
        })
        .collect();
    text(json!({
        "componentId": node_key(ed, p, m),
        "name": node(doc, m)?.name,
        "revisions": list,
    }))
}

pub(super) fn restore_component_revision(ed: &mut Editor, a: &Args) -> ToolResult {
    let (p, m) = main_arg(ed, a)?;
    let id = (a.num("revisionId"))
        .filter(|n| n.fract() == 0.0 && (1.0..=u32::MAX as f64).contains(n))
        .ok_or(
            "missing required argument `revisionId`, a revision id from get_component_revisions",
        )? as u32;
    let before = ed.revisions(p, m).last().map(|r| r.id);
    let latest = ed.with_page(p, |ed| ed.restore_revision(m, id))?;
    text(json!({
        "componentId": node_key(ed, p, m),
        "restored": id,
        "revisionId": latest,
        // False when the main already looked like that revision.
        "changed": before != Some(latest),
        "instanceCount": instance_count(ed, p, m),
    }))
}
