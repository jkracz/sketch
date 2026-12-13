//! Hidden, read-only copies of published components, stored in the file manifest.
//! Instances use stable component and source layer ids to keep overrides across updates.

use super::tokens::{Keyed, TokenSet, replace_linked};
use super::{Document, Node, NodeId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(from = "Stored", into = "Stored")]
pub struct LinkedComponent {
    /// `<system>/<component>` (`linked_id`).
    pub id: String,
    pub system: String,
    pub name: String,
    /// The main, as the only root, and its layers. Bindings use this file's linked ids.
    /// Shared, because every token edit snapshots the token set for undo.
    pub doc: Arc<Document>,
}

impl LinkedComponent {
    /// `nodes` holds the main, with no parent, and its layers.
    pub fn new(id: String, system: &str, name: String, nodes: Vec<Node>) -> LinkedComponent {
        let next_id = nodes.iter().map(|n| n.id.0).max().unwrap_or(0) + 1;
        let root = (nodes.iter())
            .filter(|n| n.parent.is_none())
            .map(|n| n.id)
            .take(1)
            .collect();
        let doc = Document {
            name: name.clone(),
            nodes: nodes
                .into_iter()
                .map(|n| (n.id, n))
                .collect::<HashMap<_, _>>(),
            root,
            next_id,
        };
        LinkedComponent {
            id,
            system: system.to_string(),
            name,
            doc: Arc::new(doc),
        }
    }

    pub fn main(&self) -> Option<NodeId> {
        self.doc.root.first().copied()
    }

    pub fn size(&self) -> (f64, f64) {
        (self.main().and_then(|m| self.doc.get(m))).map_or((0.0, 0.0), |m| (m.rect.w, m.rect.h))
    }
}

impl PartialEq for LinkedComponent {
    fn eq(&self, o: &Self) -> bool {
        (self.id == o.id && self.system == o.system && self.name == o.name)
            && (Arc::ptr_eq(&self.doc, &o.doc) || self.doc == o.doc)
    }
}

impl Keyed for LinkedComponent {
    fn key(&self) -> &str {
        &self.id
    }
}

/// Store parents before children for repeatable saves.
#[derive(Serialize, Deserialize)]
struct Stored {
    id: String,
    system: String,
    name: String,
    nodes: Vec<Node>,
}

impl From<Stored> for LinkedComponent {
    fn from(s: Stored) -> LinkedComponent {
        LinkedComponent::new(s.id, &s.system, s.name, s.nodes)
    }
}

impl From<LinkedComponent> for Stored {
    fn from(c: LinkedComponent) -> Stored {
        let nodes = (c
            .main()
            .map(|m| c.doc.subtree(m))
            .unwrap_or_default()
            .iter())
        .filter_map(|id| c.doc.get(*id).cloned())
        .collect();
        Stored {
            id: c.id,
            system: c.system,
            name: c.name,
            nodes,
        }
    }
}

impl TokenSet {
    /// Grouped by system, then sorted by name.
    pub fn components(&self) -> &[LinkedComponent] {
        &self.components
    }

    pub fn component(&self, id: &str) -> Option<&LinkedComponent> {
        self.components.iter().find(|c| c.id == id)
    }

    /// A component by its id, its name, or `<system name>/<component name>`, ignoring case.
    /// The first match wins when two systems have a component of that name.
    pub fn find_component(&self, name: &str) -> Option<&LinkedComponent> {
        let name = name.trim();
        let is = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
        let system_name = |c: &LinkedComponent| self.system(&c.system).map(|s| s.name.as_str());
        (self.component(name))
            .or_else(|| self.components.iter().find(|c| is(&c.name, name)))
            .or_else(|| {
                let (sys, comp) = name.rsplit_once('/')?;
                (self.components.iter())
                    .find(|c| is(&c.name, comp) && system_name(c).is_some_and(|s| is(s, sys)))
            })
    }

    pub fn with_components(mut self, components: Vec<LinkedComponent>) -> TokenSet {
        self.components = components;
        self
    }

    /// Keep the system's position in the list and return removed components.
    pub fn replace_components(
        &mut self,
        system: &str,
        new: Vec<LinkedComponent>,
    ) -> Vec<LinkedComponent> {
        replace_linked(&mut self.components, |c| c.system == system, new)
    }
}

/// Component properties a layer of a main shows. An instance sets a property by changing
/// the bound layer, so a property's value is that layer's text or visibility override and
/// survives syncs and new versions of a design system like any other override.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PropRefs {
    /// A text property: its value is this text layer's text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// A boolean property: its value is whether this layer shows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visible: Option<String>,
}

impl PropRefs {
    pub fn is_empty(&self) -> bool {
        self.text.is_none() && self.visible.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropKind {
    Text,
    Boolean,
    Variant,
}

impl PropKind {
    pub fn label(self) -> &'static str {
        match self {
            PropKind::Text => "text",
            PropKind::Boolean => "boolean",
            PropKind::Variant => "variant",
        }
    }
}

/// One property of a component, as an instance sets it.
#[derive(Debug, Clone, PartialEq)]
pub struct PropDef {
    pub name: String,
    pub kind: PropKind,
    /// The main's text, "true" or "false", or the default variant's value.
    pub default: String,
    /// A variant property's values, the default's first.
    pub options: Vec<String>,
    /// The main's layers a text or boolean property sets.
    pub layers: Vec<NodeId>,
}

fn same(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// Attributes of `<x-sketch-instance>` that aren't properties.
pub const RESERVED_PROPS: [&str; 5] = ["component", "style", "class", "id", "layer-name"];

/// Names work as HTML attributes: a letter, then letters, digits, `_` or `-`.
pub fn check_prop_name(name: &str) -> Result<(), String> {
    let ok = name.len() <= 40
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    let lower = name.to_ascii_lowercase();
    if !ok {
        return Err(format!(
            "`{name}` can't name a property: start with a letter and use only letters, digits, \
             `_` and `-`, up to 40 characters"
        ));
    }
    if RESERVED_PROPS.contains(&lower.as_str())
        || lower.starts_with("data-")
        || lower.starts_with("aria-")
    {
        return Err(format!(
            "`{name}` can't name a property: <x-sketch-instance> uses that attribute"
        ));
    }
    Ok(())
}

pub fn parse_bool(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" | "show" => Some(true),
        "false" | "no" | "off" | "0" | "hide" => Some(false),
        _ => None,
    }
}

/// The text and boolean properties of a main's layers, in the order given. Two layers can
/// share a property; the first one's value is the default.
pub fn layer_props<'a>(layers: impl IntoIterator<Item = &'a Node>) -> Vec<PropDef> {
    let mut out: Vec<PropDef> = Vec::new();
    for n in layers {
        let text = n.props.text.as_ref().zip(n.kind.text());
        let refs = text
            .map(|(p, t)| (p, PropKind::Text, t.clone()))
            .into_iter()
            .chain(
                (n.props.visible.as_ref()).map(|p| (p, PropKind::Boolean, n.visible.to_string())),
            );
        for (name, kind, default) in refs {
            match out
                .iter_mut()
                .find(|d| same(&d.name, name) && d.kind == kind)
            {
                Some(d) => d.layers.push(n.id),
                None => out.push(PropDef {
                    name: name.clone(),
                    kind,
                    default,
                    options: Vec::new(),
                    layers: vec![n.id],
                }),
            }
        }
    }
    out
}

/// The properties of a set's variants, given each one's values, the default first. Values
/// keep the order the variants list them in.
pub fn variant_props(members: &[&BTreeMap<String, String>]) -> Vec<PropDef> {
    let mut out: Vec<PropDef> = Vec::new();
    for m in members {
        for (k, v) in m.iter() {
            match out.iter_mut().find(|d| same(&d.name, k)) {
                Some(d) if !d.options.iter().any(|o| same(o, v)) => d.options.push(v.clone()),
                Some(_) => {}
                None => out.push(PropDef {
                    name: k.clone(),
                    kind: PropKind::Variant,
                    default: v.clone(),
                    options: vec![v.clone()],
                    layers: Vec::new(),
                }),
            }
        }
    }
    out
}

/// The variant for `want` (property name to value, any case). Names that aren't variant
/// properties are skipped. Properties `want` leaves out stay as close to the default (the
/// first member) as they can.
pub fn pick_variant(
    members: &[&BTreeMap<String, String>],
    want: &[(String, String)],
) -> Result<usize, String> {
    let defs = variant_props(members);
    let wanted: Vec<(&PropDef, &str)> = (want.iter())
        .filter_map(|(k, v)| Some((defs.iter().find(|d| same(&d.name, k))?, v.as_str())))
        .collect();
    for (d, v) in &wanted {
        if !d.options.iter().any(|o| same(o, v)) {
            return Err(format!(
                "`{}` is one of {}, not `{v}`",
                d.name,
                d.options.join(" | ")
            ));
        }
    }
    let value = |m: &BTreeMap<String, String>, name: &str| {
        m.iter()
            .find(|(k, _)| same(k, name))
            .map(|(_, v)| v.clone())
    };
    let fits = |m: &BTreeMap<String, String>| {
        (wanted.iter()).all(|(d, v)| value(m, &d.name).is_some_and(|x| same(&x, v)))
    };
    let default = members.first().copied();
    let score = |m: &BTreeMap<String, String>| {
        (defs.iter())
            .filter(
                |d| match (value(m, &d.name), default.and_then(|dm| value(dm, &d.name))) {
                    (Some(x), Some(y)) => same(&x, &y),
                    (x, y) => x == y,
                },
            )
            .count()
    };
    let best = (members.iter().enumerate())
        .filter(|(_, m)| fits(m))
        .max_by_key(|(i, m)| (score(m), std::cmp::Reverse(*i)));
    match best {
        Some((i, _)) => Ok(i),
        None => Err(format!(
            "no variant has {}. Its variants: {}",
            (wanted.iter())
                .map(|(d, v)| format!("{}={v}", d.name))
                .collect::<Vec<_>>()
                .join(", "),
            (members.iter())
                .map(|m| variant_label(m))
                .collect::<Vec<_>>()
                .join("; ")
        )),
    }
}

/// `base`'s values with `want`'s on top, for picking a variant near `base`.
pub fn overlay(
    base: &BTreeMap<String, String>,
    want: &[(String, String)],
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = (base.iter())
        .filter(|(k, _)| !want.iter().any(|(w, _)| same(w, k)))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    out.extend(want.iter().cloned());
    out
}

/// Member `current`, kept unless `want` sets a variant value, then the member nearest it
/// that has `want`'s values. With no current member, nearest the default.
pub fn pick_from(
    members: &[&BTreeMap<String, String>],
    current: Option<usize>,
    want: &[(String, String)],
) -> Result<usize, String> {
    let defs = variant_props(members);
    let changes = (want.iter()).any(|(k, _)| defs.iter().any(|d| same(&d.name, k)));
    match current {
        Some(i) if !changes => Ok(i),
        Some(i) => pick_variant(members, &overlay(members[i], want)),
        None => pick_variant(members, want),
    }
}

/// `variant=primary, state=default`.
pub fn variant_label(m: &BTreeMap<String, String>) -> String {
    (m.iter())
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(", ")
}

impl TokenSet {
    /// The variants in `c`'s set, default first: the system's components with its name that
    /// have variant values. Just `c` when it isn't a variant.
    pub fn variants<'a>(&'a self, c: &'a LinkedComponent) -> Vec<&'a LinkedComponent> {
        fn values(c: &LinkedComponent) -> Option<&BTreeMap<String, String>> {
            c.main().and_then(|m| c.doc.get(m)).map(|m| &m.variant)
        }
        if values(c).is_none_or(BTreeMap::is_empty) {
            return vec![c];
        }
        let mut set: Vec<&LinkedComponent> = (self.components.iter())
            .filter(|o| o.system == c.system && same(&o.name, &c.name))
            .filter(|o| values(o).is_some_and(|v| !v.is_empty()))
            .collect();
        // Main ids grow as the source file makes them, so the first one made is the default.
        set.sort_by(|a, b| (a.main(), &a.id).cmp(&(b.main(), &b.id)));
        set
    }

    /// Like `find_component`, then the variant of its set that `want` picks.
    pub fn find_variant(
        &self,
        name: &str,
        want: &[(String, String)],
    ) -> Result<Option<&LinkedComponent>, String> {
        let Some(c) = self.find_component(name) else {
            return Ok(None);
        };
        // A component without a main can't be placed; `variants` keeps only sets with one.
        if c.main().and_then(|m| c.doc.get(m)).is_none() {
            return Ok(None);
        }
        let set = self.variants(c);
        let values: Vec<&BTreeMap<String, String>> = (set.iter())
            .filter_map(|c| c.main().and_then(|m| c.doc.get(m)).map(|m| &m.variant))
            .collect();
        // An id names one variant; a name, the set.
        let current = (self.component(name.trim()).is_some())
            .then(|| set.iter().position(|o| o.id == c.id))
            .flatten();
        let i = pick_from(&values, current, want).map_err(|e| format!("{}: {e}", c.name))?;
        Ok(Some(set[i]))
    }
}

#[cfg(test)]
mod prop_tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn want(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn variants_pick_by_value_and_fall_back_to_the_default() {
        let a = map(&[("variant", "primary"), ("state", "default")]);
        let b = map(&[("variant", "secondary"), ("state", "default")]);
        let c = map(&[("variant", "secondary"), ("state", "disabled")]);
        let d = map(&[("variant", "primary"), ("state", "disabled")]);
        let set = [&a, &b, &c, &d];
        assert_eq!(pick_variant(&set, &[]), Ok(0));
        assert_eq!(
            pick_variant(&set, &want(&[("Variant", "Secondary")])),
            Ok(1)
        );
        assert_eq!(pick_variant(&set, &want(&[("state", "disabled")])), Ok(3));
        assert_eq!(pick_variant(&set, &want(&[("label", "Save")])), Ok(0));
        assert_eq!(pick_from(&set, Some(2), &want(&[("label", "Save")])), Ok(2));
        assert_eq!(
            pick_from(&set, Some(2), &want(&[("variant", "primary")])),
            Ok(3)
        );
        let err = pick_variant(&set, &want(&[("variant", "ghost")])).unwrap_err();
        assert!(err.contains("primary | secondary"), "{err}");

        let props = variant_props(&set);
        assert_eq!(props[0].name, "state");
        assert_eq!(props[0].options, ["default", "disabled"]);
        assert_eq!(props[1].default, "primary");
    }

    #[test]
    fn a_missing_combination_is_an_error() {
        let a = map(&[("variant", "primary"), ("state", "default")]);
        let b = map(&[("variant", "secondary"), ("state", "disabled")]);
        let err = pick_variant(
            &[&a, &b],
            &want(&[("variant", "primary"), ("state", "disabled")]),
        )
        .unwrap_err();
        assert!(err.starts_with("no variant has"), "{err}");
    }

    #[test]
    fn names_must_work_as_attributes() {
        assert!(check_prop_name("showIcon").is_ok());
        assert!(check_prop_name("trailing-action").is_ok());
        for bad in [
            "",
            "2x",
            "has space",
            "style",
            "Component",
            "data-x",
            "aria-label",
        ] {
            assert!(check_prop_name(bad).is_err(), "{bad}");
        }
    }
}
