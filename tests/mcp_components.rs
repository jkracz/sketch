use serde_json::{Value, json};
use sketch_rs::mcp::{Out, exec};
use sketch_rs::model::{Color, NodeId};
use sketch_rs::project::Store;

fn host() -> exec::SessionHost {
    let s = Store::open(
        std::env::temp_dir().join(format!("sketch-rs-mcp-comp-{:016x}", fastrand::u64(..))),
    )
    .unwrap();
    let mut h = exec::SessionHost::new(s);
    h.session.create(&mut h.ed, "Kit").unwrap();
    h
}

fn try_call(h: &mut exec::SessionHost, name: &str, args: Value) -> Result<Value, String> {
    exec::call(h, name, &args).map(|outs| match outs.into_iter().next() {
        Some(Out::Text(t)) => serde_json::from_str(&t).unwrap_or(Value::String(t)),
        _ => Value::Null,
    })
}

fn call(h: &mut exec::SessionHost, name: &str, args: Value) -> Value {
    try_call(h, name, args).unwrap_or_else(|e| panic!("{name} failed: {e}"))
}

fn num(id: &Value) -> NodeId {
    NodeId(
        id.as_str()
            .unwrap()
            .rsplit(':')
            .next()
            .unwrap()
            .parse()
            .unwrap(),
    )
}

fn write(h: &mut exec::SessionHost, target: &str, html: &str) -> Value {
    call(
        h,
        "write_html",
        json!({"targetNodeId": target, "mode": "insert-children", "html": html}),
    )
}

const BUTTON: &str = "<div layer-name=\"Button\" style=\"display:flex;padding:8px 16px;\
    background:#2563eb;border-radius:8px\"><p style=\"color:#ffffff\">Label</p></div>";

fn kit(h: &mut exec::SessionHost) -> (String, String) {
    let b = write(h, "root", BUTTON);
    let frame = b["createdNodeIds"][0].as_str().unwrap().to_string();
    let c = call(
        h,
        "create_component",
        json!({"nodeIds": [frame], "name": "Button/Primary"}),
    );
    assert_eq!(
        c["componentId"],
        frame.as_str(),
        "a frame converts in place"
    );
    let ab = call(
        h,
        "create_artboard",
        json!({"name": "Screen", "styles": {"width": "400px", "height": "300px"}}),
    );
    (frame, ab["id"].as_str().unwrap().to_string())
}

fn text_of(h: &exec::SessionHost, page: usize, id: &Value) -> String {
    h.ed.page_doc(page)
        .get(num(id))
        .unwrap()
        .kind
        .text()
        .unwrap()
        .to_string()
}

#[test]
fn an_agent_builds_and_publishes_a_component_library() {
    let mut h = host();
    let (main, artboard) = kit(&mut h);

    let info = call(&mut h, "get_basic_info", json!({}));
    assert_eq!(info["components"][0]["id"], main.as_str(), "{info}");
    assert_eq!(info["components"][0]["name"], "Button/Primary");

    let w = write(
        &mut h,
        &artboard,
        "<x-sketch-instance component=\"button/primary\"/>",
    );
    let inst = w["instances"][0].clone();
    assert_eq!(inst["component"], "Button/Primary", "{w}");
    let label = inst["textLayers"][0]["id"].clone();
    let node = call(&mut h, "get_node_info", json!({"nodeId": inst["id"]}));
    assert_eq!(node["instanceOf"], "Button/Primary");
    assert_eq!(node["mainComponentId"], main.as_str());

    call(
        &mut h,
        "set_text_content",
        json!({"updates": [{"nodeId": label, "textContent": "Buy"}]}),
    );
    let l = call(&mut h, "get_node_info", json!({"nodeId": label}));
    assert_eq!(l["overrides"][0], "text", "{l}");
    assert_eq!(l["instanceRootId"], inst["id"]);
    call(
        &mut h,
        "update_styles",
        json!({"updates": [{"nodeIds": [main], "styles": {"backgroundColor": "#dc2626"}}]}),
    );
    let red = Some(Color::rgb(0xdc, 0x26, 0x26));
    assert_eq!(h.ed.doc.get(num(&inst["id"])).unwrap().style.fill(), red);
    assert_eq!(text_of(&h, 0, &label), "Buy");
    call(&mut h, "reset_overrides", json!({"nodeIds": [inst["id"]]}));
    assert_eq!(text_of(&h, 0, &label), "Label");

    let p = call(&mut h, "create_page", json!({"name": "Screens"}));
    let page = p["pageId"].as_str().unwrap();
    let w2 = call(
        &mut h,
        "write_html",
        json!({"targetNodeId": "root", "mode": "insert-children", "pageId": page,
               "html": format!("<x-sketch-instance component=\"{main}\"/>")}),
    );
    let far = w2["instances"][0]["id"].clone();
    let n = call(&mut h, "get_node_info", json!({"nodeId": far}));
    assert_eq!(n["mainComponentId"], main.as_str(), "{n}");
    assert_eq!(h.ed.active_page, 0, "the user's page doesn't change");
    let m = call(&mut h, "get_node_info", json!({"nodeId": main}));
    assert_eq!(m["instanceCount"], 2);

    let d = call(&mut h, "detach_instances", json!({"nodeIds": [far, label]}));
    assert_eq!(d["detached"], json!([far]));
    assert_eq!(d["skipped"][0]["id"], label);
    let n = call(&mut h, "get_node_info", json!({"nodeId": far}));
    assert!(n.get("instanceOf").is_none(), "{n}");
    assert_eq!(h.ed.page_doc(1).get(num(&far)).unwrap().style.fill(), red);

    call(&mut h, "publish_design_system", json!({"prefix": "kit"}));
    let sys = call(
        &mut h,
        "get_design_system",
        json!({"id": "kit", "types": ["component"]}),
    );
    assert!(sys.to_string().contains("Button/Primary"), "{sys}");
}

#[test]
fn several_layers_wrap_into_one_component_in_one_undo_step() {
    let mut h = host();
    let a = write(
        &mut h,
        "root",
        "<div style=\"width:20px;height:20px;background:red\"></div>",
    );
    let b = write(
        &mut h,
        "root",
        "<div style=\"width:20px;height:20px;background:blue\"></div>",
    );
    let (a, b) = (
        a["createdNodeIds"][0].clone(),
        b["createdNodeIds"][0].clone(),
    );
    h.ed.selection = vec![num(&a)];
    let c = call(&mut h, "create_component", json!({"nodeIds": [a, b]}));
    assert_eq!(c["wrapped"], true);
    let comp = num(&c["componentId"]);
    assert_eq!(h.ed.doc.get(comp).unwrap().children, vec![num(&a), num(&b)]);
    assert_eq!(h.ed.selection, vec![num(&a)], "the user's selection stays");
    call(&mut h, "undo", json!({}));
    assert!(h.ed.doc.get(comp).is_none());
    assert_eq!(h.ed.doc.root, vec![num(&a), num(&b)], "one undo step");
}

#[test]
fn invalid_component_operations_are_rejected() {
    let mut h = host();
    let (main, artboard) = kit(&mut h);

    assert!(
        try_call(
            &mut h,
            "write_html",
            json!({"targetNodeId": main, "mode": "insert-children",
               "html": "<x-sketch-instance component=\"Button/Primary\"/>"}),
        )
        .is_err()
    );

    let w = write(
        &mut h,
        &artboard,
        "<x-sketch-instance component=\"Button/Primary\"/>",
    );
    let label = w["instances"][0]["textLayers"][0]["id"].clone();
    call(
        &mut h,
        "create_component",
        json!({"nodeIds": [artboard], "name": "Screen"}),
    );
    assert!(
        try_call(
            &mut h,
            "write_html",
            json!({"targetNodeId": main, "mode": "insert-children",
               "html": "<x-sketch-instance component=\"Screen\"/>"}),
        )
        .is_err()
    );

    assert!(try_call(&mut h, "create_component", json!({"nodeIds": [label]})).is_err());

    let wrap = write(
        &mut h,
        "root",
        "<div><div layer-name=\"Badge\" style=\"width:20px;height:20px\"></div></div>",
    );
    let wrap = wrap["createdNodeIds"][0].clone();
    let badge = call(&mut h, "get_node_info", json!({"nodeId": wrap}))["childIds"][0].clone();
    call(&mut h, "create_component", json!({"nodeIds": [badge]}));
    assert!(
        try_call(
            &mut h,
            "write_html",
            json!({"targetNodeId": wrap, "mode": "replace",
               "html": "<x-sketch-instance component=\"Badge\"/>"}),
        )
        .is_err()
    );

    let dup = write(&mut h, "root", BUTTON);
    call(
        &mut h,
        "create_component",
        json!({"nodeIds": [dup["createdNodeIds"][0]], "name": "Button/Primary"}),
    );
    assert!(
        try_call(
            &mut h,
            "write_html",
            json!({"targetNodeId": "root", "mode": "insert-children",
               "html": "<x-sketch-instance component=\"Button/Primary\"/>"}),
        )
        .is_err()
    );

    for tool in ["reset_overrides", "detach_instances"] {
        assert!(try_call(&mut h, tool, json!({"nodeIds": [main]})).is_err());
    }

    assert!(
        try_call(
            &mut h,
            "write_html",
            json!({"targetNodeId": "root", "mode": "insert-children",
               "html": "<x-sketch-instance component=\"Nope\"/>"}),
        )
        .is_err()
    );
}

#[test]
fn a_root_instance_goes_to_free_space_not_onto_its_main() {
    let mut h = host();
    let m = write(
        &mut h,
        "root",
        "<div style=\"position:absolute;left:300px;top:40px;width:80px;height:30px\"></div>",
    );
    let main = m["createdNodeIds"][0].clone();
    call(
        &mut h,
        "create_component",
        json!({"nodeIds": [main], "name": "Chip"}),
    );
    let w = write(&mut h, "root", "<x-sketch-instance component=\"Chip\"/>");
    let doc = &h.ed.doc;
    let (a, b) = (
        doc.world_rect(num(&main)).unwrap(),
        doc.world_rect(num(&w["instances"][0]["id"])).unwrap(),
    );
    assert!(!a.intersects(&b), "{a:?} overlaps {b:?}");
}

#[test]
fn repeated_rows_in_one_write_suggest_a_component() {
    let mut h = host();
    let row = "<div style=\"display:flex;gap:8px;padding:12px;background:#f4f4f5;\
               border-radius:6px\"><p style=\"font-weight:600\">Row</p><p>Detail</p></div>";
    let rows: String = (1..=5)
        .map(|i| row.replace("Row", &format!("Row {i}")))
        .collect();
    let w = write(
        &mut h,
        "root",
        &format!("<div style=\"display:flex;flex-direction:column\">{rows}</div>"),
    );
    let list = h.ed.doc.get(num(&w["createdNodeIds"][0])).unwrap();
    assert_eq!(list.children.len(), 5, "hints don't change what gets built");
    let hints = w["componentHints"].as_array().expect("a hint for the rows");
    assert_eq!(hints.len(), 1, "{w}");
    let named: Vec<NodeId> = (hints[0]["nodeIds"].as_array().unwrap().iter())
        .map(num)
        .collect();
    assert_eq!(named, list.children, "{w}");
    assert!(
        hints[0]["hint"]
            .as_str()
            .unwrap()
            .contains("create_component"),
        "{w}"
    );
}

#[test]
fn one_off_layers_and_placed_instances_get_no_component_hint() {
    let mut h = host();
    let (_, artboard) = kit(&mut h);
    let two = write(
        &mut h,
        &artboard,
        "<div style=\"display:flex\"><div style=\"padding:4px\"><p>A</p></div>\
         <div style=\"padding:4px\"><p>B</p></div></div>",
    );
    assert!(two.get("componentHints").is_none(), "{two}");
    let mixed = write(
        &mut h,
        &artboard,
        "<div style=\"display:flex\"><div style=\"padding:4px\"><p>A</p></div>\
         <div style=\"padding:6px\"><p>B</p></div><div style=\"padding:8px\"><p>C</p></div></div>",
    );
    assert!(mixed.get("componentHints").is_none(), "{mixed}");
    let placed = write(
        &mut h,
        &artboard,
        &"<x-sketch-instance component=\"Button/Primary\"/>".repeat(4),
    );
    assert_eq!(placed["instances"].as_array().unwrap().len(), 4);
    assert!(placed.get("componentHints").is_none(), "{placed}");
}

/// A button with an icon and a label, in `color`.
fn icon_button(color: &str) -> String {
    format!(
        "<div layer-name=\"Button\" style=\"display:flex;gap:8px;padding:8px 16px;\
         background:{color}\"><div layer-name=\"Icon\" style=\"width:16px;height:16px;\
         background:#ffffff\"></div><p layer-name=\"Label\" style=\"color:#ffffff\">Label</p></div>"
    )
}

/// Two variants of "Button", primary (blue) first, each with label and icon properties.
fn button_set(h: &mut exec::SessionHost) -> (String, String) {
    let mut mains = Vec::new();
    for (variant, color) in [("primary", "#2563eb"), ("secondary", "#16a34a")] {
        let frame = write(h, "root", &icon_button(color))["createdNodeIds"][0].clone();
        let c = call(
            h,
            "create_component",
            json!({"nodeIds": [frame], "name": "Button", "variant": {"variant": variant},
                   "properties": {"label": {"type": "text", "layer": "Label"},
                                  "icon": {"type": "boolean", "layer": "Icon"}}}),
        );
        assert_eq!(c["variant"], json!({"variant": variant}), "{c}");
        mains.push(c["componentId"].as_str().unwrap().to_string());
    }
    (mains[0].clone(), mains[1].clone())
}

fn layer<'a>(h: &'a exec::SessionHost, root: &Value, name: &str) -> &'a sketch_rs::model::Node {
    let doc = &h.ed.doc;
    doc.subtree(num(root))
        .into_iter()
        .map(|id| doc.get(id).unwrap())
        .find(|n| n.name == name)
        .unwrap()
}

#[test]
fn an_agent_places_a_variant_with_properties_in_one_call() {
    let mut h = host();
    let (primary, secondary) = button_set(&mut h);
    let green = Some(Color::rgb(0x16, 0xa3, 0x4a));
    let blue = Some(Color::rgb(0x25, 0x63, 0xeb));

    let m = call(&mut h, "get_node_info", json!({"nodeId": primary}));
    assert_eq!(
        m["properties"],
        json!([
            {"name": "variant", "type": "variant", "default": "primary", "options": ["primary", "secondary"]},
            {"name": "icon", "type": "boolean", "default": true},
            {"name": "label", "type": "text", "default": "Label"},
        ]),
        "{m}"
    );
    let info = call(&mut h, "get_basic_info", json!({}));
    assert_eq!(
        info["components"][0]["properties"][1]["name"], "label",
        "{info}"
    );

    let w = write(
        &mut h,
        "root",
        "<x-sketch-instance component=\"Button\" variant=\"secondary\" label=\"Save\" icon=\"false\"/>",
    );
    let inst = w["instances"][0].clone();
    assert_eq!(
        inst["properties"],
        json!({"variant": "secondary", "label": "Save", "icon": false}),
        "{w}"
    );
    assert_eq!(h.ed.doc.get(num(&inst["id"])).unwrap().style.fill(), green);
    assert_eq!(layer(&h, &inst["id"], "Label").kind.text().unwrap(), "Save");
    assert!(!layer(&h, &inst["id"], "Icon").visible);

    let by_id = write(
        &mut h,
        "root",
        &format!("<x-sketch-instance component=\"{secondary}\"/>"),
    );
    assert_eq!(
        by_id["instances"][0]["properties"]["variant"], "secondary",
        "an id names its own variant: {by_id}"
    );

    let plain = write(&mut h, "root", "<x-sketch-instance component=\"button\"/>");
    let plain = &plain["instances"][0];
    assert_eq!(
        plain["properties"]["variant"], "primary",
        "the first made is the default"
    );
    assert_eq!(h.ed.doc.get(num(&plain["id"])).unwrap().style.fill(), blue);

    // Swapping the variant keeps the label and icon this instance set.
    let s = call(
        &mut h,
        "set_instance_properties",
        json!({"nodeIds": [inst["id"]], "properties": {"variant": "primary"}}),
    );
    assert_eq!(
        s["updated"][0]["properties"],
        json!({"variant": "primary", "label": "Save", "icon": false}),
        "{s}"
    );
    assert_eq!(h.ed.doc.get(num(&inst["id"])).unwrap().style.fill(), blue);
    call(
        &mut h,
        "set_instance_properties",
        json!({"nodeIds": [inst["id"]], "properties": {"icon": true, "label": "Go"}}),
    );
    assert!(layer(&h, &inst["id"], "Icon").visible);
    // Values are overrides, so they survive edits to the main.
    let main_label = layer_key(&h, &primary, "Label");
    call(
        &mut h,
        "set_text_content",
        json!({"updates": [{"nodeId": main_label, "textContent": "Buy"}]}),
    );
    assert_eq!(layer(&h, &inst["id"], "Label").kind.text().unwrap(), "Go");
    assert_eq!(layer(&h, &plain["id"], "Label").kind.text().unwrap(), "Buy");

    for (html, says) in [
        (
            "<x-sketch-instance component=\"Button\" variant=\"ghost\"/>",
            "primary | secondary",
        ),
        (
            "<x-sketch-instance component=\"Button\" lable=\"Save\"/>",
            "no property `lable`",
        ),
        (
            "<x-sketch-instance component=\"Button\" icon=\"maybe\"/>",
            "true or false",
        ),
    ] {
        let err = try_call(
            &mut h,
            "write_html",
            json!({"targetNodeId": "root", "mode": "insert-children", "html": html}),
        )
        .unwrap_err();
        assert!(err.contains(says), "{html}: {err}");
    }
    let err = try_call(
        &mut h,
        "set_instance_properties",
        json!({"nodeIds": [inst["id"]], "properties": {"variant": "ghost"}}),
    )
    .unwrap_err();
    assert!(err.contains("primary | secondary"), "{err}");

    // Renaming a property in one call keeps its layer bound.
    let r = call(
        &mut h,
        "create_component",
        json!({"nodeIds": [secondary], "properties": {"caption": {"type": "text", "layer": "Label"}, "label": null}}),
    );
    let names: Vec<&str> = (r["properties"].as_array().unwrap().iter())
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["variant", "icon", "caption"], "{r}");

    // A variant name can't also be another variant's property.
    let f = write(&mut h, "root", &icon_button("#000000"))["createdNodeIds"][0].clone();
    let err = try_call(
        &mut h,
        "create_component",
        json!({"nodeIds": [f], "name": "Button", "variant": {"label": "big"}}),
    )
    .unwrap_err();
    assert!(err.contains("both a variant and a property"), "{err}");

    // A primary inside the secondary main can't become a secondary.
    let nested = write(
        &mut h,
        &secondary,
        "<x-sketch-instance component=\"Button\" variant=\"primary\"/>",
    );
    let err = try_call(
        &mut h,
        "set_instance_properties",
        json!({"nodeIds": [nested["instances"][0]["id"]], "properties": {"variant": "secondary"}}),
    )
    .unwrap_err();
    assert!(err.contains("hold an instance of itself"), "{err}");
}

#[test]
fn swaps_in_one_call_cant_nest_two_components_in_each_other() {
    let mut h = host();
    let (_, a2) = button_set(&mut h);
    let mut b = Vec::new();
    for variant in ["primary", "secondary"] {
        let f = write(&mut h, "root", &icon_button("#000000"))["createdNodeIds"][0].clone();
        call(
            &mut h,
            "create_component",
            json!({"nodeIds": [f], "name": "Card", "variant": {"variant": variant}}),
        );
        b.push(f.as_str().unwrap().to_string());
    }
    let in_a = write(&mut h, &a2, "<x-sketch-instance component=\"Card\"/>");
    let in_b = write(&mut h, &b[1], "<x-sketch-instance component=\"Button\"/>");
    let ids = [&in_a["instances"][0]["id"], &in_b["instances"][0]["id"]];
    let err = try_call(
        &mut h,
        "set_instance_properties",
        json!({"nodeIds": ids, "properties": {"variant": "secondary"}}),
    )
    .unwrap_err();
    assert!(err.contains("hold an instance of itself"), "{err}");
    for id in ids {
        let i = call(&mut h, "get_node_info", json!({"nodeId": id}));
        assert_eq!(
            i["properties"]["variant"], "primary",
            "nothing changed: {i}"
        );
    }
    // Each swap alone is fine.
    call(
        &mut h,
        "set_instance_properties",
        json!({"nodeIds": [ids[0]], "properties": {"variant": "secondary"}}),
    );

    // An outer swap rebuilds the instance inside it, so they can't share a call.
    let outer = write(
        &mut h,
        "root",
        "<x-sketch-instance component=\"Button\" variant=\"secondary\"/>",
    );
    let outer = outer["instances"][0]["id"].clone();
    let inner = write(
        &mut h,
        outer.as_str().unwrap(),
        "<x-sketch-instance component=\"Card\"/>",
    );
    let inner = inner["instances"][0]["id"].clone();
    let err = try_call(
        &mut h,
        "set_instance_properties",
        json!({"nodeIds": [outer, inner], "properties": {"variant": "primary"}}),
    )
    .unwrap_err();
    assert!(err.contains("second call"), "{err}");
    let i = call(&mut h, "get_node_info", json!({"nodeId": outer}));
    assert_eq!(i["properties"]["variant"], "secondary", "{i}");
}

fn layer_key(h: &exec::SessionHost, root: &str, name: &str) -> String {
    let id = layer(h, &json!(root), name).id;
    format!("{}:{}", root.rsplit_once(':').unwrap().0, id.0)
}

#[test]
fn bad_property_declarations_are_rejected_before_anything_changes() {
    let mut h = host();
    let frame = write(&mut h, "root", &icon_button("#2563eb"))["createdNodeIds"][0].clone();
    for (props, says) in [
        (
            json!({"label": {"type": "text", "layer": "Icon"}}),
            "needs a text layer",
        ),
        (
            json!({"label": {"type": "text", "layer": "Nope"}}),
            "no layer `Nope`",
        ),
        (
            json!({"style": {"type": "boolean", "layer": "Icon"}}),
            "can't name a property",
        ),
        (
            json!({"x": {"type": "text", "layer": "Label"}, "X": {"type": "boolean", "layer": "Icon"}}),
            "both a text and a boolean",
        ),
        (
            json!({"label": {"type": "text", "layer": "Label"}, "caption": {"type": "text", "layer": "Label"}}),
            "can't be both",
        ),
    ] {
        let err = try_call(
            &mut h,
            "create_component",
            json!({"nodeIds": [frame], "properties": props}),
        )
        .unwrap_err();
        assert!(err.contains(says), "{props}: {err}");
    }
    let err = try_call(
        &mut h,
        "create_component",
        json!({"nodeIds": [frame], "variant": {"Mode": "a", "mode": "b"}}),
    )
    .unwrap_err();
    assert!(err.contains("same name"), "{err}");
    assert!(!h.ed.doc.get(num(&frame)).unwrap().component);
}

fn as_agent(h: &mut exec::SessionHost, name: &str, args: Value) -> Value {
    let c = sketch_rs::mcp::Caller {
        agent: 1,
        client: Some("claude-code".into()),
    };
    match exec::call_as(h, Some(&c), 0.0, name, &args) {
        Ok(outs) => match outs.into_iter().next() {
            Some(Out::Text(t)) => serde_json::from_str(&t).unwrap(),
            _ => Value::Null,
        },
        Err(e) => panic!("{name} failed: {e}"),
    }
}

#[test]
fn an_agent_restores_a_main_it_edited_and_the_revisions_survive_reopening() {
    let mut h = host();
    let (main, artboard) = kit(&mut h);
    let w = write(
        &mut h,
        &artboard,
        "<x-sketch-instance component=\"Button/Primary\"/>",
    );
    let inst = w["instances"][0]["id"].clone();
    let label = w["instances"][0]["textLayers"][0]["id"].clone();
    call(
        &mut h,
        "set_text_content",
        json!({"updates": [{"nodeId": label, "textContent": "Buy"}]}),
    );
    as_agent(
        &mut h,
        "update_styles",
        json!({"updates": [{"nodeIds": [main], "styles": {"backgroundColor": "#dc2626"}}]}),
    );
    let red = Some(Color::rgb(0xdc, 0x26, 0x26));
    assert_eq!(h.ed.doc.get(num(&inst)).unwrap().style.fill(), red);

    let revs = as_agent(&mut h, "get_component_revisions", json!({"nodeId": main}));
    let list = revs["revisions"].as_array().unwrap();
    assert_eq!(list.len(), 2, "{revs}");
    assert_eq!(list[0]["author"], "agent");
    assert_eq!(list[0]["agent"], "Claude Code");
    assert_eq!(list[0]["current"], true);
    assert_eq!(list[1]["author"], "user");
    assert_eq!(list[1]["current"], false);
    let before = list[1]["id"].clone();

    let r = as_agent(
        &mut h,
        "restore_component_revision",
        json!({"nodeId": main, "revisionId": before}),
    );
    assert_eq!(r["instanceCount"], 1, "{r}");
    let blue = Some(Color::rgb(0x25, 0x63, 0xeb));
    assert_eq!(h.ed.doc.get(num(&inst)).unwrap().style.fill(), blue);
    assert_eq!(
        text_of(&h, 0, &label),
        "Buy",
        "the instance keeps its override"
    );

    let revs = call(&mut h, "get_component_revisions", json!({"nodeId": main}));
    let list = revs["revisions"].as_array().unwrap();
    assert_eq!(list.len(), 3, "the restore is a new revision: {revs}");
    assert_eq!(list[0]["id"], r["revisionId"]);
    assert_eq!(list[0]["current"], true);
    assert_eq!(list[2]["current"], true, "it matches the restored one");
    assert_eq!(list[1]["current"], false);

    let err = try_call(
        &mut h,
        "get_component_revisions",
        json!({"nodeId": inst.clone()}),
    )
    .unwrap_err();
    assert!(err.contains(&format!("its main is `{}`", main)), "{err}");

    exec::Host::save(&mut h).unwrap();
    let dir = h.session.project.as_ref().unwrap().dir.clone();
    let mut h2 = exec::SessionHost::new(h.session.store.clone());
    h2.session.open(&mut h2.ed, &dir).unwrap();
    let again = call(&mut h2, "get_component_revisions", json!({"nodeId": main}));
    assert_eq!(again["revisions"], revs["revisions"], "saved with the page");
}

#[test]
fn restoring_brings_back_a_deleted_layer_and_undo_takes_it_away() {
    let mut h = host();
    let (main, artboard) = kit(&mut h);
    let w = write(
        &mut h,
        &artboard,
        "<x-sketch-instance component=\"Button/Primary\"/>",
    );
    let inst = num(&w["instances"][0]["id"]);
    let main_label = h.ed.doc.get(num(&json!(main))).unwrap().children[0];
    // The user's own edits within 30 s would share the revision that made the main.
    as_agent(
        &mut h,
        "delete_nodes",
        json!({"nodeIds": [format!("{}:{}", main.split(':').next().unwrap(), main_label.0)]}),
    );
    assert!(h.ed.doc.get(inst).unwrap().children.is_empty());
    let first = call(&mut h, "get_component_revisions", json!({"nodeId": main}))["revisions"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()["id"]
        .clone();
    call(
        &mut h,
        "restore_component_revision",
        json!({"nodeId": main, "revisionId": first}),
    );
    assert_eq!(
        h.ed.doc.get(num(&json!(main))).unwrap().children,
        [main_label]
    );
    assert_eq!(h.ed.doc.get(inst).unwrap().children.len(), 1);
    call(&mut h, "undo", json!({}));
    assert!(h.ed.doc.get(num(&json!(main))).unwrap().children.is_empty());
    let revs = call(&mut h, "get_component_revisions", json!({"nodeId": main}));
    assert_eq!(revs["revisions"][0]["current"], true, "{revs}");
}

fn revision_ids(h: &mut exec::SessionHost, main: &str) -> Vec<u64> {
    let revs = call(h, "get_component_revisions", json!({"nodeId": main}));
    (revs["revisions"].as_array().unwrap().iter())
        .map(|r| r["id"].as_u64().unwrap())
        .collect()
}

#[test]
fn a_restore_never_folds_into_the_users_edits() {
    let mut h = host();
    let (main, _) = kit(&mut h);
    as_agent(
        &mut h,
        "update_styles",
        json!({"updates": [{"nodeIds": [main], "styles": {"backgroundColor": "#dc2626"}}]}),
    );
    let style = |r: &str| json!({"updates": [{"nodeIds": [main], "styles": {"borderRadius": r}}]});
    call(&mut h, "update_styles", style("20px"));
    assert_eq!(revision_ids(&mut h, &main), [3, 2, 1]);
    call(
        &mut h,
        "restore_component_revision",
        json!({"nodeId": main, "revisionId": 2}),
    );
    assert_eq!(
        revision_ids(&mut h, &main),
        [4, 3, 2, 1],
        "the user's edit just before the restore stays"
    );
    call(&mut h, "update_styles", style("4px"));
    assert_eq!(revision_ids(&mut h, &main), [5, 4, 3, 2, 1]);
}

#[test]
fn layers_made_after_an_undo_never_take_ids_revisions_hold() {
    let mut h = host();
    let (main, _) = kit(&mut h);
    for _ in 0..3 {
        call(&mut h, "undo", json!({}));
    }
    assert!(h.ed.doc.get(num(&json!(main))).is_none());
    let b = write(&mut h, "root", BUTTON);
    let id = b["createdNodeIds"][0].as_str().unwrap();
    assert_ne!(
        id, main,
        "a new frame doesn't inherit the old main's history"
    );
    assert!(num(&json!(id)).0 > 2, "{b}");
}

#[test]
fn a_restore_that_would_nest_a_component_in_itself_fails() {
    let mut h = host();
    let box_ =
        |name: &str| format!("<div layer-name=\"{name}\" style=\"width:80px;height:80px\"></div>");
    let mut main = |name: &str| {
        let f = write(&mut h, "root", &box_(name))["createdNodeIds"][0].clone();
        call(
            &mut h,
            "create_component",
            json!({"nodeIds": [f], "name": name}),
        );
        f.as_str().unwrap().to_string()
    };
    let (a, b) = (main("A"), main("B"));
    let held = write(&mut h, &a, "<x-sketch-instance component=\"B\"/>");
    let with_b = revision_ids(&mut h, &a)[0];
    as_agent(
        &mut h,
        "delete_nodes",
        json!({"nodeIds": [held["createdNodeIds"][0]]}),
    );
    write(&mut h, &b, "<x-sketch-instance component=\"A\"/>");
    let err = try_call(
        &mut h,
        "restore_component_revision",
        json!({"nodeId": a, "revisionId": with_b}),
    )
    .unwrap_err();
    assert!(err.contains("nest the component in itself"), "{err}");
}

#[test]
fn a_restore_cant_make_two_mains_inside_it_hold_each_other() {
    let mut h = host();
    let a = write(
        &mut h,
        "root",
        "<div layer-name=\"A\" style=\"width:200px;height:200px\">\
         <div layer-name=\"B\" style=\"width:80px;height:80px\"></div></div>",
    );
    let (a, b) = (
        a["createdNodeIds"][0].as_str().unwrap().to_string(),
        layer_key(&h, a["createdNodeIds"][0].as_str().unwrap(), "B"),
    );
    call(
        &mut h,
        "create_component",
        json!({"nodeIds": [b], "name": "B"}),
    );
    call(
        &mut h,
        "create_component",
        json!({"nodeIds": [a], "name": "A"}),
    );
    let c = write(
        &mut h,
        "root",
        "<div layer-name=\"C\" style=\"width:80px;height:80px\"></div>",
    );
    let c = c["createdNodeIds"][0].as_str().unwrap().to_string();
    call(
        &mut h,
        "create_component",
        json!({"nodeIds": [c], "name": "C"}),
    );
    let held = as_agent(
        &mut h,
        "write_html",
        json!({"targetNodeId": b, "mode": "insert-children", "html": "<x-sketch-instance component=\"C\"/>"}),
    );
    let with_c = revision_ids(&mut h, &a)[0];
    as_agent(
        &mut h,
        "delete_nodes",
        json!({"nodeIds": [held["createdNodeIds"][0]]}),
    );
    as_agent(
        &mut h,
        "write_html",
        json!({"targetNodeId": c, "mode": "insert-children", "html": "<x-sketch-instance component=\"B\"/>"}),
    );
    let err = try_call(
        &mut h,
        "restore_component_revision",
        json!({"nodeId": a, "revisionId": with_c}),
    )
    .unwrap_err();
    assert!(err.contains("nest the component in itself"), "{err}");
}

#[test]
fn a_restore_checks_cycles_through_mains_moved_out_since() {
    let mut h = host();
    let a = write(
        &mut h,
        "root",
        "<div layer-name=\"A\" style=\"width:300px;height:200px\">\
         <div layer-name=\"B\" style=\"width:80px;height:80px\"></div></div>",
    );
    let a = a["createdNodeIds"][0].as_str().unwrap().to_string();
    let b = layer_key(&h, &a, "B");
    call(
        &mut h,
        "create_component",
        json!({"nodeIds": [b], "name": "B"}),
    );
    call(
        &mut h,
        "create_component",
        json!({"nodeIds": [a], "name": "A"}),
    );
    let inst = as_agent(
        &mut h,
        "write_html",
        json!({"targetNodeId": a, "mode": "insert-children", "html": "<x-sketch-instance component=\"B\"/>"}),
    );
    let with_b = revision_ids(&mut h, &a)[0];
    as_agent(
        &mut h,
        "move_nodes",
        json!({"moves": [{"nodeId": b, "parentId": "root"}]}),
    );
    as_agent(
        &mut h,
        "delete_nodes",
        json!({"nodeIds": [inst["createdNodeIds"][0]]}),
    );
    as_agent(
        &mut h,
        "write_html",
        json!({"targetNodeId": b, "mode": "insert-children", "html": "<x-sketch-instance component=\"A\"/>"}),
    );
    let err = try_call(
        &mut h,
        "restore_component_revision",
        json!({"nodeId": a, "revisionId": with_b}),
    )
    .unwrap_err();
    assert!(err.contains("nest the component in itself"), "{err}");
}
