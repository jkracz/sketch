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
