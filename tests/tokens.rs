//! Design tokens end to end: agents drive them over the MCP tools, a project on disk keeps
//! them, and the app shows them.

mod common;
use common::*;
use serde_json::{Value, json};
use sketch_rs::mcp::{Out, exec};
use sketch_rs::model::{Color, LetterSpacing, NodeId, NodeKind, TokenProp};
use sketch_rs::project::Store;
use sketch_rs::render::frame;
use sketch_rs::ui::{SidebarTab, UiState};

fn host() -> exec::SessionHost {
    let dir = std::env::temp_dir().join(format!("sketch-rs-tokens-{:016x}", fastrand::u64(..)));
    let mut h = exec::SessionHost::new(Store::open(dir).unwrap());
    h.session.create(&mut h.ed, "Tokens").unwrap();
    h
}

fn call(h: &mut exec::SessionHost, name: &str, args: Value) -> Value {
    match exec::call(h, name, &args) {
        Ok(outs) => match outs.into_iter().next() {
            Some(Out::Text(t)) => serde_json::from_str(&t).unwrap_or(Value::String(t)),
            _ => Value::Null,
        },
        Err(e) => panic!("{name} failed: {e}"),
    }
}

fn node(id: &Value) -> NodeId {
    let n = id.as_str().unwrap().rsplit(':').next().unwrap();
    NodeId(n.parse().unwrap())
}

fn seed(h: &mut exec::SessionHost) {
    let r = call(
        h,
        "create_tokens",
        json!({"tokens": [
            {"type": "color", "name": "--color-surface", "value": "#ffffff", "description": "Cards"},
            {"type": "color", "name": "--color-brand", "value": "#2f6bff"},
            {"type": "color", "name": "--color-action", "value": "var(--color-brand)"},
            {"type": "spacing", "name": "--space-md", "value": "16px"},
            {"type": "radius", "name": "--radius-lg", "value": "12px"},
            {"type": "opacity", "name": "--muted", "value": 0.123456},
            {"type": "fontSize", "name": "--text-title", "value": "24px"},
        ]}),
    );
    assert_eq!(r["count"], 7);
    assert!(
        r["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["result"] == "created"),
        "{r}"
    );
}

fn artboard(h: &mut exec::SessionHost) -> Value {
    let r = call(
        h,
        "create_artboard",
        json!({"name": "Card", "styles": {
            "width": "360px", "height": "240px",
            "backgroundColor": "var(--color-surface)",
            "padding": "var(--space-md)", "gap": "var(--space-md)",
            "borderRadius": "var(--radius-lg)",
        }}),
    );
    r["id"].clone()
}

#[test]
fn get_tokens_lists_filters_and_formats() {
    let mut h = host();
    seed(&mut h);
    let all = call(&mut h, "get_tokens", json!({}));
    let list = all["tokens"].as_array().unwrap();
    assert_eq!(list.len(), 7);
    assert_eq!(list[0]["name"], "--color-surface");
    assert_eq!(list[0]["description"], "Cards");
    assert_eq!(
        list[2]["value"], "var(--color-brand)",
        "aliases stay aliases"
    );

    let colors = call(&mut h, "get_tokens", json!({"types": ["color"]}));
    assert_eq!(colors["tokens"].as_array().unwrap().len(), 3);
    let by_name = call(&mut h, "get_tokens", json!({"namePattern": "--COLOR-*"}));
    assert_eq!(by_name["tokens"].as_array().unwrap().len(), 3);
    let both = call(
        &mut h,
        "get_tokens",
        json!({"namePattern": "*space*", "types": ["color"]}),
    );
    assert_eq!(both["tokens"].as_array().unwrap().len(), 0);

    let css = call(&mut h, "get_tokens", json!({"format": "css"}));
    let css = css.as_str().unwrap();
    assert!(css.starts_with(":root {"), "{css}");
    assert!(css.contains("--color-action: var(--color-brand);"), "{css}");
    let tw = call(&mut h, "get_tokens", json!({"format": "tailwind"}));
    assert!(tw.as_str().unwrap().starts_with("@theme {"), "{tw}");

    let info = call(&mut h, "get_basic_info", json!({}));
    assert_eq!(info["tokens"].as_array().unwrap().len(), 7);
}

#[test]
fn bad_entries_fail_alone() {
    let mut h = host();
    seed(&mut h);
    let r = call(
        &mut h,
        "create_tokens",
        json!({"tokens": [
            {"type": "color", "name": "--bad", "value": "not-a-color"},
            {"type": "color", "name": "--good", "value": "#000000"},
            {"type": "spacing", "name": "--x", "value": "var(--color-brand)"},
            {"type": "nonsense", "name": "--y", "value": "1"},
        ]}),
    );
    let t = r["tokens"].as_array().unwrap();
    assert_eq!(t[0]["result"], "error");
    assert_eq!(t[1]["result"], "created");
    assert_eq!(t[2]["result"], "error");
    assert_eq!(t[3]["result"], "error");

    let r = call(
        &mut h,
        "set_tokens",
        json!({"tokens": [
            {"name": "--color-brand", "value": "var(--color-action)"},
            {"name": "--missing", "value": "#000"},
        ]}),
    );
    let t = r["tokens"].as_array().unwrap();
    assert!(
        t[0]["message"].as_str().unwrap().contains("Circular"),
        "{r}"
    );
    assert!(
        t[1]["message"].as_str().unwrap().contains("not found"),
        "{r}"
    );
}

#[test]
fn var_binds_and_set_tokens_reaches_every_page() {
    let mut h = host();
    seed(&mut h);
    let ab = artboard(&mut h);
    let id = node(&ab);
    call(&mut h, "create_page", json!({"name": "Two"}));
    let pages = call(&mut h, "get_basic_info", json!({}));
    let second = pages["pages"][1]["id"].clone();
    let other = call(
        &mut h,
        "create_artboard",
        json!({"name": "Other", "pageId": second, "styles": {
            "width": "100px", "height": "100px", "backgroundColor": "var(--color-surface)",
        }}),
    );

    let n = h.ed.doc.get(id).unwrap();
    assert_eq!(n.style.fill(), Some(Color::WHITE));
    for prop in [
        TokenProp::Fill,
        TokenProp::Padding,
        TokenProp::Gap,
        TokenProp::Radius,
    ] {
        assert!(n.tokens.contains_key(&prop), "{prop:?}: {:?}", n.tokens);
    }

    let styles = call(&mut h, "get_computed_styles", json!({"nodeIds": [ab]}));
    let s = styles.as_object().unwrap().values().next().unwrap();
    assert_eq!(s["backgroundColor"], "var(--color-surface)", "{s}");
    assert_eq!(s["borderRadius"], "var(--radius-lg)", "{s}");

    call(
        &mut h,
        "set_tokens",
        json!({"tokens": [
            {"name": "--color-surface", "value": "#101014", "newName": "--color-card"},
            {"name": "--radius-lg", "value": "20px"},
        ]}),
    );
    let n = h.ed.doc.get(id).unwrap();
    assert_eq!(n.style.fill(), Some(Color::rgb(0x10, 0x10, 0x14)));
    assert_eq!(n.style.corner_radius, 20.0);
    let parked = h.ed.page_doc(1).get(node(&other["id"])).unwrap();
    assert_eq!(parked.style.fill(), Some(Color::rgb(0x10, 0x10, 0x14)));

    let styles = call(&mut h, "get_computed_styles", json!({"nodeIds": [ab]}));
    let s = styles.as_object().unwrap().values().next().unwrap();
    assert_eq!(
        s["backgroundColor"], "var(--color-card)",
        "renames stay bound"
    );
}

#[test]
fn write_html_binds_text_and_boxes() {
    let mut h = host();
    seed(&mut h);
    let ab = artboard(&mut h);
    let r = call(
        &mut h,
        "write_html",
        json!({
            "targetNodeId": ab, "mode": "insert-children",
            "html": "<div style=\"background-color: var(--color-action); padding: var(--space-md); border: 2px solid var(--color-brand); opacity: var(--muted)\">\
                     <div style=\"color: var(--color-surface); font-size: var(--text-title)\">Save</div></div>",
        }),
    );
    assert_eq!(r["createdNodeIds"].as_array().unwrap().len(), 1, "{r}");
    let doc = &h.ed.doc;
    let text = doc
        .nodes
        .values()
        .find(|n| matches!(n.kind, NodeKind::Text { .. }))
        .unwrap();
    assert_eq!(text.kind.font_size(), Some(24.0));
    assert!(
        text.tokens.contains_key(&TokenProp::Fill),
        "{:?}",
        text.tokens
    );
    assert!(text.tokens.contains_key(&TokenProp::FontSize));
    let boxed = doc.get(text.parent.unwrap()).unwrap();
    assert_eq!(boxed.style.fill(), Some(Color::rgb(0x2f, 0x6b, 0xff)));
    assert!(boxed.tokens.contains_key(&TokenProp::Fill));
    assert_eq!(boxed.style.stroke, Some(Color::rgb(0x2f, 0x6b, 0xff)));
    assert!(
        !boxed.tokens.contains_key(&TokenProp::Stroke),
        "part of a shorthand doesn't bind"
    );
    assert_eq!(boxed.style.opacity, 0.123456, "full precision survives CSS");
    assert!(
        boxed.tokens.contains_key(&TokenProp::Opacity),
        "{:?}",
        boxed.tokens
    );
}

#[test]
fn inline_spans_get_token_values_without_binding() {
    let mut h = host();
    seed(&mut h);
    let ab = artboard(&mut h);
    call(
        &mut h,
        "write_html",
        json!({
            "targetNodeId": ab, "mode": "insert-children",
            "html": "<p style=\"color: #000000\">Plain <span style=\"color: var(--color-brand); font-size: var(--text-title)\">bright</span></p>",
        }),
    );
    let text =
        h.ed.doc
            .nodes
            .values()
            .find(|n| matches!(n.kind, NodeKind::Text { .. }))
            .unwrap();
    let span = &text.text_style.spans[0];
    assert_eq!(span.color, Some(Color::rgb(0x2f, 0x6b, 0xff)), "{span:?}");
    assert_eq!(span.size, Some(24.0), "{span:?}");
    assert!(!text.tokens.contains_key(&TokenProp::FontSize));
}

#[test]
fn update_styles_with_a_plain_value_detaches() {
    let mut h = host();
    seed(&mut h);
    let ab = artboard(&mut h);
    let id = node(&ab);
    call(
        &mut h,
        "update_styles",
        json!({"updates": [{"nodeIds": [ab], "styles": {"backgroundColor": "#123456"}}]}),
    );
    let n = h.ed.doc.get(id).unwrap();
    assert!(!n.tokens.contains_key(&TokenProp::Fill));
    assert!(
        n.tokens.contains_key(&TokenProp::Padding),
        "others stay bound"
    );
    call(
        &mut h,
        "set_tokens",
        json!({"tokens": [{"name": "--color-surface", "value": "#000000"}]}),
    );
    let n = h.ed.doc.get(id).unwrap();
    assert_eq!(n.style.fill(), Some(Color::rgb(0x12, 0x34, 0x56)));
}

#[test]
fn border_width_tokens_bind_the_stroke_width() {
    let mut h = host();
    seed(&mut h);
    call(
        &mut h,
        "create_tokens",
        json!({"tokens": [
            {"type": "borderWidth", "name": "--border-thick", "value": "2px"},
            {"type": "borderWidth", "name": "--border-none", "value": 0},
        ]}),
    );
    let ab = artboard(&mut h);
    let r = call(
        &mut h,
        "write_html",
        json!({
            "targetNodeId": ab, "mode": "insert-children",
            "html": "<div style=\"width: 40px; height: 40px; border-style: solid; \
                     border-color: var(--color-brand); border-width: var(--border-thick)\"></div>",
        }),
    );
    let key = r["createdNodeIds"][0].clone();
    let id = node(&key);
    let n = h.ed.doc.get(id).unwrap();
    assert_eq!(n.style.stroke_width, 2.0);
    assert!(
        n.tokens.contains_key(&TokenProp::StrokeWidth),
        "{:?}",
        n.tokens
    );

    let border = |h: &mut exec::SessionHost| {
        let styles = call(h, "get_computed_styles", json!({"nodeIds": [key]}));
        let s = styles.as_object().unwrap().values().next().unwrap();
        s["border"].as_str().unwrap().to_string()
    };
    assert_eq!(
        border(&mut h),
        "var(--border-thick) solid var(--color-brand)"
    );
    let jsx = call(&mut h, "get_jsx", json!({"nodeId": key}));
    assert!(
        jsx.as_str()
            .unwrap()
            .contains("var(--border-thick) solid var(--color-brand)"),
        "{jsx}"
    );

    call(
        &mut h,
        "set_tokens",
        json!({"tokens": [{"name": "--border-thick", "value": "4px"}]}),
    );
    assert_eq!(h.ed.doc.get(id).unwrap().style.stroke_width, 4.0);
    let css = call(&mut h, "get_tokens", json!({"format": "css"}));
    assert!(
        css.as_str().unwrap().contains("--border-thick: 4px;"),
        "{css}"
    );

    let set = |h: &mut exec::SessionHost, styles: Value| {
        call(
            h,
            "update_styles",
            json!({"updates": [{"nodeIds": [key], "styles": styles}]}),
        );
    };
    let bound = |h: &exec::SessionHost| {
        let n = h.ed.doc.get(id).unwrap();
        n.tokens.get(&TokenProp::StrokeWidth).cloned()
    };
    let thick = bound(&h);
    set(&mut h, json!({"borderWidth": "3px"}));
    assert_eq!(bound(&h), None, "a plain value detaches");
    assert_eq!(border(&mut h), "3px solid var(--color-brand)");

    set(&mut h, json!({"strokeWidth": "var(--border-thick)"}));
    assert_eq!(bound(&h), thick);
    assert_eq!(h.ed.doc.get(id).unwrap().style.stroke_width, 4.0);

    set(
        &mut h,
        json!({"borderColor": "rgba(0, 0, 0, 0.5)", "borderWidth": "var(--border-none)"}),
    );
    assert_eq!(h.ed.doc.get(id).unwrap().style.stroke_width, 0.0);
    assert_eq!(
        border(&mut h),
        "var(--border-none) solid rgba(0, 0, 0, 0.502)"
    );

    set(&mut h, json!({"borderColor": "#ff0000"}));
    assert_eq!(border(&mut h), "var(--border-none) solid #ff0000");
    let r = call(
        &mut h,
        "write_html",
        json!({
            "targetNodeId": ab, "mode": "insert-children",
            "html": "<div style=\"width: 40px; height: 40px; \
                     border-width: var(--border-none); border-color: #ff0000\"></div>",
        }),
    );
    let n = h.ed.doc.get(node(&r["createdNodeIds"][0])).unwrap();
    assert_eq!(n.style.stroke_width, 0.0);
    assert!(n.tokens.contains_key(&TokenProp::StrokeWidth));
}

#[test]
fn deleting_keeps_values_and_flattens_aliases() {
    let mut h = host();
    seed(&mut h);
    let ab = artboard(&mut h);
    let id = node(&ab);
    let r = call(
        &mut h,
        "set_tokens",
        json!({"tokens": [
            {"name": "--color-brand", "delete": true},
            {"name": "--color-surface", "delete": true},
        ]}),
    );
    assert_eq!(r["tokens"][0]["result"], "deleted");
    assert_eq!(h.ed.doc.get(id).unwrap().style.fill(), Some(Color::WHITE));
    let left = call(&mut h, "get_tokens", json!({"types": ["color"]}));
    assert_eq!(left["tokens"][0]["name"], "--color-action");
    assert_eq!(left["tokens"][0]["value"], "#2f6bff");
}

#[test]
fn dtcg_files_round_trip_and_reimports_update_bound_layers() {
    let mut h = host();
    seed(&mut h);
    let ab = artboard(&mut h);
    let doc = call(&mut h, "get_tokens", json!({"format": "dtcg"}));

    let mut other = host();
    let r = call(
        &mut other,
        "import_tokens",
        json!({"tokens": doc.to_string()}),
    );
    assert_eq!(r["created"].as_array().unwrap().len(), 7, "{r}");
    let css = |h: &mut exec::SessionHost| {
        let css = call(h, "get_tokens", json!({"format": "css"}));
        let mut lines: Vec<String> = css.as_str().unwrap().lines().map(String::from).collect();
        lines.sort();
        lines
    };
    assert_eq!(css(&mut other), css(&mut h));

    let mut changed = doc;
    changed["color"]["surface"]["$value"] = json!("#101014");
    let r = call(&mut h, "import_tokens", json!({"tokens": changed}));
    assert_eq!(r["updated"], json!(["--color-surface"]), "{r}");
    assert_eq!(r["unchanged"], 6);
    let fill = |h: &exec::SessionHost| h.ed.doc.get(node(&ab)).unwrap().style.fill();
    assert_eq!(fill(&h), Some(Color::rgb(0x10, 0x10, 0x14)));
    call(&mut h, "undo", json!({}));
    assert_eq!(fill(&h), Some(Color::WHITE));
}

#[test]
fn one_call_is_one_undo_step() {
    let mut h = host();
    seed(&mut h);
    call(&mut h, "undo", json!({}));
    assert!(h.ed.tokens.is_empty());
    call(&mut h, "redo", json!({}));
    assert_eq!(h.ed.tokens.len(), 7);
}

#[test]
fn tokens_and_bindings_survive_closing_the_project() {
    let mut h = host();
    seed(&mut h);
    let ab = artboard(&mut h);
    let id = node(&ab);
    let dir = h.session.project.as_ref().unwrap().dir.clone();
    h.session.save(&mut h.ed).unwrap();

    let mut again = exec::SessionHost::new(h.session.store.clone());
    again.session.open(&mut again.ed, &dir).unwrap();
    assert_eq!(again.ed.tokens.len(), 7);
    assert_eq!(again.ed.tokens, h.ed.tokens);
    call(
        &mut again,
        "set_tokens",
        json!({"tokens": [{"name": "--color-surface", "value": "#ff0000"}]}),
    );
    let n = again.ed.doc.get(id).unwrap();
    assert_eq!(n.style.fill(), Some(Color::rgb(255, 0, 0)), "still bound");

    // Token-only changes are saved too, including to pages that are not open.
    again.session.save(&mut again.ed).unwrap();
    let mut third = exec::SessionHost::new(h.session.store.clone());
    third.session.open(&mut third.ed, &dir).unwrap();
    let n = third.ed.doc.get(id).unwrap();
    assert_eq!(n.style.fill(), Some(Color::rgb(255, 0, 0)));
}

/// The MCP id of a 32px text node bound to `--tracking-tight`, which is -0.025em.
fn tracked_text(h: &mut exec::SessionHost) -> Value {
    call(
        h,
        "create_tokens",
        json!({"tokens": [{"name": "--tracking-tight", "type": "letterSpacing", "value": "-0.025em"}]}),
    );
    let ab = artboard(h);
    call(
        h,
        "write_html",
        json!({
            "targetNodeId": ab, "mode": "insert-children",
            "html": "<div style=\"font-size: 32px; letter-spacing: var(--tracking-tight)\">Heading</div>",
        }),
    );
    let text = (h.ed.doc.nodes.values())
        .find(|n| matches!(n.kind, NodeKind::Text { .. }))
        .unwrap();
    let (page, _) = ab.as_str().unwrap().rsplit_once(':').unwrap();
    json!(format!("{page}:{}", text.id.0))
}

#[test]
fn em_tracking_tokens_stay_bound_when_the_font_size_changes() {
    let mut h = host();
    let text = tracked_text(&mut h);
    let id = node(&text);

    call(
        &mut h,
        "update_styles",
        json!({"updates": [{"nodeIds": [text], "styles": {"fontSize": "16px"}}]}),
    );
    let n = h.ed.doc.get(id).unwrap();
    assert!(n.tokens.contains_key(&TokenProp::LetterSpacing));
    assert_eq!(
        n.text_style.letter_spacing,
        LetterSpacing::Em { em: -0.025 }
    );

    let listed = call(&mut h, "get_tokens", json!({}));
    assert!(listed.to_string().contains("-0.025em"), "{listed}");
    let styles = call(&mut h, "get_computed_styles", json!({"nodeIds": [text]}));
    let s = styles.as_object().unwrap().values().next().unwrap();
    assert_eq!(s["letterSpacing"], "var(--tracking-tight)", "{s}");

    call(
        &mut h,
        "set_tokens",
        json!({"tokens": [{"name": "--tracking-tight", "value": "2px"}]}),
    );
    let n = h.ed.doc.get(id).unwrap();
    assert_eq!(n.text_style.letter_spacing, LetterSpacing::Px(2.0));
    assert!(n.tokens.contains_key(&TokenProp::LetterSpacing));
}

#[test]
fn em_tracking_survives_closing_the_project() {
    let mut h = host();
    let id = node(&tracked_text(&mut h));
    let dir = h.session.project.as_ref().unwrap().dir.clone();
    h.session.save(&mut h.ed).unwrap();

    let mut again = exec::SessionHost::new(h.session.store.clone());
    again.session.open(&mut again.ed, &dir).unwrap();
    assert_eq!(again.ed.tokens, h.ed.tokens);
    let n = again.ed.doc.get(id).unwrap();
    assert_eq!(
        n.text_style.letter_spacing,
        LetterSpacing::Em { em: -0.025 }
    );
    assert!(n.tokens.contains_key(&TokenProp::LetterSpacing));
}

#[test]
fn projects_without_tokens_keep_their_file_shape() {
    let mut h = host();
    let dir = h.session.project.as_ref().unwrap().dir.clone();
    h.session.save(&mut h.ed).unwrap();
    let manifest = std::fs::read_to_string(dir.join("project.json")).unwrap();
    assert!(!manifest.contains("tokens"), "{manifest}");
}

#[test]
fn an_oversized_token_cannot_make_a_project_unreadable() {
    let mut h = host();
    let r = call(
        &mut h,
        "create_tokens",
        json!({"tokens": [{"type": "spacing", "name": "--huge", "value": "1e308rem"}]}),
    );
    let dir = h.session.project.as_ref().unwrap().dir.clone();
    h.session.save(&mut h.ed).unwrap();
    let mut again = exec::SessionHost::new(h.session.store.clone());
    again.session.open(&mut again.ed, &dir).unwrap();
    assert_eq!(r["tokens"][0]["result"], "error", "{r}");
}

#[test]
fn undoing_a_delete_keeps_a_rename_made_on_another_page() {
    let mut h = host();
    call(
        &mut h,
        "create_tokens",
        json!({"tokens": [
            {"type": "spacing", "name": "--a", "value": "4px"},
            {"type": "spacing", "name": "--b", "value": "8px"},
        ]}),
    );
    call(
        &mut h,
        "set_tokens",
        json!({"tokens": [{"name": "--a", "delete": true}]}),
    );
    h.ed.add_page();
    call(
        &mut h,
        "set_tokens",
        json!({"tokens": [{"name": "--b", "newName": "--renamed"}]}),
    );
    h.ed.switch_page(0);
    h.ed.undo();
    assert!(
        h.ed.tokens.by_css_name("--a").is_some(),
        "the delete is undone"
    );
    assert!(
        h.ed.tokens.by_css_name("--renamed").is_some(),
        "the other page's rename stays"
    );
}

#[test]
fn sticky_fills_bind_through_the_background() {
    let mut h = host();
    seed(&mut h);
    let r = call(
        &mut h,
        "create_shape",
        json!({"type": "sticky", "text": "Note", "x": 0, "y": 0, "styles": {
            "backgroundColor": "var(--color-brand)",
        }}),
    );
    let id = node(&r["id"]);
    let n = h.ed.doc.get(id).unwrap();
    assert_eq!(n.style.fill(), Some(Color::rgb(0x2f, 0x6b, 0xff)));
    assert!(n.tokens.contains_key(&TokenProp::Fill), "{:?}", n.tokens);
    let styles = call(&mut h, "get_computed_styles", json!({"nodeIds": [r["id"]]}));
    let s = styles.as_object().unwrap().values().next().unwrap();
    assert_eq!(s["backgroundColor"], "var(--color-brand)", "{s}");

    call(
        &mut h,
        "set_tokens",
        json!({"tokens": [{"name": "--color-brand", "value": "#000000"}]}),
    );
    assert_eq!(h.ed.doc.get(id).unwrap().style.fill(), Some(Color::BLACK));
}

#[test]
fn m6_tokens_panel_screenshot() {
    let Some(g) = gpu() else { return };
    let mut h = host();
    seed(&mut h);
    let ab = artboard(&mut h);
    call(
        &mut h,
        "write_html",
        json!({
            "targetNodeId": ab, "mode": "insert-children",
            "html": "<div style=\"font-size: var(--text-title); color: #1c1c1e\">Monthly report</div>\
                     <div style=\"background-color: var(--color-action); padding: var(--space-md); border-radius: var(--radius-lg)\">\
                     <span style=\"color: var(--color-surface)\">Download</span></div>",
        }),
    );
    let id = node(&ab);
    let button =
        h.ed.doc
            .nodes
            .values()
            .find(|n| n.parent == Some(id) && n.is_frame())
            .map(|n| n.id)
            .unwrap();
    h.ed.selection = vec![button];
    let mut st = UiState {
        project_name: "Tokens".into(),
        save_state: "Saved".into(),
        sidebar: SidebarTab::Tokens,
        ..Default::default()
    };
    let action =
        h.ed.tokens
            .by_css_name("--color-action")
            .unwrap()
            .id
            .clone();
    st.tokens.open(&h.ed, &action);
    let img = frame::capture(g, &mut h.ed, &mut st, [1280.0, 800.0], 2.0, |ed| {
        let b = ed.doc.content_bounds().unwrap();
        ed.camera.fit(&b, ed.viewport, 120.0, 1.0);
    });
    img.save(shot("milestone6_tokens.png")).unwrap();
}

#[test]
fn modes_reach_layers_stylesheets_and_agents() {
    let mut h = host();
    let r = call(
        &mut h,
        "create_tokens",
        json!({"tokens": [
            {"type": "color", "name": "--bg", "value": "#ffffff", "modes": {"Dark": "#111111"}},
            {"type": "color", "name": "--card", "value": "var(--bg)"},
            {"type": "color", "name": "--x", "value": "#000000", "modes": {"Dusk": "#000000"}},
        ]}),
    );
    assert_eq!(r["tokens"][1]["result"], "created", "{r}");
    assert!(
        r["tokens"][2]["message"]
            .as_str()
            .unwrap()
            .contains("Unknown mode"),
        "{r}"
    );

    let list = call(&mut h, "get_tokens", json!({}));
    assert_eq!(list["modes"], json!(["Light", "Dark"]));
    assert_eq!(list["tokens"][0]["modes"], json!({"Dark": "#111111"}));
    assert!(list["tokens"][1].get("modes").is_none(), "{list}");
    let css = call(&mut h, "get_tokens", json!({"format": "css"}));
    let dark = css
        .as_str()
        .unwrap()
        .split_once("[data-theme=\"dark\"]")
        .unwrap()
        .1;
    assert!(
        dark.contains("--bg: #111111;") && dark.contains("--card: var(--bg);"),
        "{css}"
    );

    let r = call(
        &mut h,
        "write_html",
        json!({
            "targetNodeId": "root", "mode": "insert-children",
            "html": "<div data-theme=\"dark\" style=\"background-color: var(--bg); width: 100px; height: 100px\">\
                     <div style=\"background-color: var(--card); border: 1px solid var(--bg); width: 10px; height: 10px\"></div></div>",
        }),
    );
    let frame = node(&r["createdNodeIds"][0]);
    let child = h.ed.doc.get(frame).unwrap().children[0];
    let dark = Color::rgb(0x11, 0x11, 0x11);
    let n = h.ed.doc.get(child).unwrap();
    assert_eq!(n.style.fill(), Some(dark));
    assert_eq!(
        n.style.stroke,
        Some(dark),
        "unbound var() takes the mode too"
    );
    assert!(n.tokens.contains_key(&TokenProp::Fill));

    let set_mode = |h: &mut exec::SessionHost, mode: &str| {
        call(
            h,
            "update_styles",
            json!({"updates": [{"nodeIds": [r["createdNodeIds"][0]], "styles": {"mode": mode}}]}),
        )
    };
    set_mode(&mut h, "Light");
    assert_eq!(
        h.ed.doc.get(child).unwrap().style.fill(),
        Some(Color::WHITE)
    );
    call(
        &mut h,
        "set_tokens",
        json!({"tokens": [{"name": "--bg", "modes": {"Dark": "#222222"}}]}),
    );
    set_mode(&mut h, "dark");
    let n = h.ed.doc.get(child).unwrap();
    assert_eq!(n.style.fill(), Some(Color::rgb(0x22, 0x22, 0x22)));
    assert!(
        n.tokens.contains_key(&TokenProp::Fill),
        "switching modes keeps bindings"
    );
    let dir = h.session.project.as_ref().unwrap().dir.clone();
    h.session.save(&mut h.ed).unwrap();
    let mut reopened = exec::SessionHost::new(h.session.store.clone());
    reopened.session.open(&mut reopened.ed, &dir).unwrap();
    h = reopened;
    let bg = h.ed.tokens.by_css_name("--bg").unwrap();
    assert_eq!(
        h.ed.tokens.resolve_in(&bg.id, Some("Dark")),
        Some(sketch_rs::model::TokenValue::Color(Color::rgb(
            0x22, 0x22, 0x22
        )))
    );
    let jsx = call(&mut h, "get_jsx", json!({"nodeId": r["createdNodeIds"][0]}));
    assert!(jsx.to_string().contains("data-theme=\\\"dark\\\""), "{jsx}");
    call(
        &mut h,
        "set_tokens",
        json!({"tokens": [{"name": "--bg", "modes": {"Dark": null}}]}),
    );
    assert_eq!(
        h.ed.doc.get(child).unwrap().style.fill(),
        Some(Color::WHITE)
    );
}

#[test]
fn full_documents_without_data_theme_write_without_warnings() {
    let mut h = host();
    let r = call(
        &mut h,
        "write_html",
        json!({
            "targetNodeId": "root", "mode": "insert-children",
            "html": "<html><body><div style=\"width: 10px; height: 10px\"></div></body></html>",
        }),
    );
    assert!(r.get("warnings").is_none(), "{r}");
}

#[test]
fn shapes_and_instances_keep_their_frames_mode() {
    let mut h = host();
    call(
        &mut h,
        "create_tokens",
        json!({"tokens": [{"type": "color", "name": "--bg", "value": "#ffffff", "modes": {"Dark": "#111111"}}]}),
    );
    let r = call(
        &mut h,
        "write_html",
        json!({
            "targetNodeId": "root", "mode": "insert-children",
            "html": "<div data-theme=\"dark\" style=\"width: 200px; height: 200px\"></div>\
                     <div style=\"background-color: var(--bg); width: 50px; height: 50px\"></div>",
        }),
    );
    let key = |id: NodeId| {
        let page = r["createdNodeIds"][0]
            .as_str()
            .unwrap()
            .rsplit_once(':')
            .unwrap()
            .0;
        format!("{page}:{}", id.0)
    };
    let shape = call(
        &mut h,
        "create_shape",
        json!({"type": "rectangle", "parentId": r["createdNodeIds"][0], "width": 10, "height": 10,
               "styles": {"border": "1px solid var(--bg)"}}),
    );
    let dark = Color::rgb(0x11, 0x11, 0x11);
    let stroke = h.ed.doc.get(node(&shape["id"])).unwrap().style.stroke;
    assert_eq!(stroke, Some(dark), "{shape}");

    h.ed.selection = vec![node(&r["createdNodeIds"][1])];
    h.ed.create_component();
    let main = h.ed.selection[0];
    h.ed.instance_of_selection();
    let inst = h.ed.selection[0];
    call(
        &mut h,
        "update_styles",
        json!({"updates": [{"nodeIds": [key(inst)], "styles": {"mode": "Dark"}}]}),
    );
    call(
        &mut h,
        "update_styles",
        json!({"updates": [{"nodeIds": [key(main)], "styles": {"opacity": 0.5}}]}),
    );
    assert_eq!(h.ed.doc.get(inst).unwrap().mode.as_deref(), Some("dark"));
    assert_eq!(h.ed.doc.get(inst).unwrap().style.fill(), Some(dark));
    // The main shows white in Light; setting white by hand still detaches.
    call(
        &mut h,
        "update_styles",
        json!({"updates": [{"nodeIds": [key(inst)], "styles": {"backgroundColor": "#ffffff"}}]}),
    );
    let n = h.ed.doc.get(inst).unwrap();
    assert_eq!(n.style.fill(), Some(Color::WHITE));
    assert!(n.tokens.is_empty());

    h.ed.selection = vec![main];
    h.ed.instance_of_selection();
    let other = h.ed.selection[0];
    call(
        &mut h,
        "update_styles",
        json!({"updates": [{"nodeIds": [key(other)], "styles": {"backgroundColor": "nope", "border": "1px solid #ffffff"}}]}),
    );
    let overrides = &h
        .ed
        .doc
        .get(other)
        .unwrap()
        .instance
        .as_ref()
        .unwrap()
        .overrides;
    assert!(overrides.contains(&"stroke".to_string()), "{overrides:?}");
    assert!(
        !overrides.contains(&"fills".to_string()),
        "an ignored style edits nothing: {overrides:?}"
    );
}

#[test]
fn deleting_a_token_keeps_a_text_styles_other_modes() {
    let mut h = host();
    call(
        &mut h,
        "create_tokens",
        json!({"tokens": [{"type": "fontSize", "name": "--size", "value": "12px", "modes": {"Dark": "48px"}}]}),
    );
    call(
        &mut h,
        "create_text_styles",
        json!({"styles": [{"name": "Body", "fontSize": "var(--size)"}]}),
    );
    let dark = call(
        &mut h,
        "create_artboard",
        json!({"name": "Dark", "styles": {"width": "320px", "height": "200px"}}),
    )["id"]
        .clone();
    call(
        &mut h,
        "update_styles",
        json!({"updates": [{"nodeIds": [dark], "styles": {"mode": "Dark"}}]}),
    );
    let r = call(
        &mut h,
        "write_html",
        json!({"targetNodeId": dark, "mode": "insert-children", "html": "<p class=\"body\">Hi</p>"}),
    );
    let text = r["createdNodeIds"][0].clone();
    let size = |h: &mut exec::SessionHost| {
        let s = call(h, "get_computed_styles", json!({"nodeIds": [text]}));
        s.as_object().unwrap().values().next().unwrap()["fontSize"].clone()
    };
    assert_eq!(size(&mut h), "48px");

    call(
        &mut h,
        "set_tokens",
        json!({"tokens": [{"name": "--size", "delete": true}]}),
    );
    assert_eq!(size(&mut h), "48px");
    let list = call(&mut h, "get_tokens", json!({}));
    let style = &list["textStyles"][0];
    assert_eq!(
        style["modes"],
        json!({"Dark": {"fontSize": "48px"}}),
        "{list}"
    );

    call(
        &mut h,
        "set_text_styles",
        json!({"styles": [{"name": "body", "fontSize": "20px"}]}),
    );
    assert_eq!(size(&mut h), "20px");
    let list = call(&mut h, "get_tokens", json!({}));
    assert!(list["textStyles"][0].get("modes").is_none(), "{list}");
}

/// Writes `html` into a file whose `--ink` is black in Light and white in Dark.
fn write_icon(h: &mut exec::SessionHost, html: &str) -> Value {
    call(
        h,
        "create_tokens",
        json!({"tokens": [
            {"type": "color", "name": "--ink", "value": "#101010", "modes": {"Dark": "#fafafa"}},
            {"type": "color", "name": "--glass", "value": "#10101080", "modes": {"Dark": "#fafafa80"}},
            {"type": "borderWidth", "name": "--line", "value": "3px"},
        ]}),
    );
    call(
        h,
        "write_html",
        json!({"targetNodeId": "root", "mode": "insert-children", "html": html}),
    )
}

fn paths(h: &exec::SessionHost) -> Vec<&sketch_rs::model::Node> {
    let mut v: Vec<_> = (h.ed.doc.nodes.values())
        .filter(|n| matches!(n.kind, NodeKind::Path { .. }))
        .collect();
    v.sort_by_key(|n| n.id.0);
    v
}

const LIGHT: Color = Color::rgb(0x10, 0x10, 0x10);
const DARK: Color = Color::rgb(0xfa, 0xfa, 0xfa);

#[test]
fn svg_strokes_follow_their_token_when_the_mode_changes() {
    let icon = |svg: &str, text: &str| {
        format!(
            "<div style=\"width: 40px; height: 40px; color: {text}\"><svg width=\"24\" height=\"24\" \
             viewBox=\"0 0 24 24\" {svg}><path d=\"M5 12h14\"/><path d=\"m12 5 7 7-7 7\"/></svg></div>"
        )
    };
    for html in [
        icon("fill=\"none\" stroke=\"var(--ink)\"", "red"),
        icon("fill=\"none\" stroke=\"currentColor\"", "var(--ink)"),
        icon(
            "fill=\"none\" stroke=\"currentColor\" color=\"var(--ink)\"",
            "red",
        ),
        icon(
            "fill=\"none\" stroke=\"currentColor\" style=\"color: var(--ink)\"",
            "red",
        ),
        icon("style=\"fill: none; stroke: var(--ink)\"", "red"),
    ] {
        let mut h = host();
        let r = write_icon(&mut h, &html);
        assert!(r.get("warnings").is_none(), "{html}: {r}");
        let colors = |h: &exec::SessionHost| -> Vec<_> {
            paths(h).iter().map(|n| n.style.stroke.unwrap()).collect()
        };
        assert_eq!(colors(&h), [LIGHT, LIGHT], "{html}");
        let frame = h.ed.doc.get(paths(&h)[0].parent.unwrap()).unwrap();
        assert_eq!(frame.style.stroke, None, "the icon's frame has no border");
        for (mode, want) in [("Dark", DARK), ("Light", LIGHT)] {
            call(
                &mut h,
                "update_styles",
                json!({"updates": [{"nodeIds": [r["createdNodeIds"][0]], "styles": {"mode": mode}}]}),
            );
            assert_eq!(colors(&h), [want, want], "{html} in {mode}");
        }
    }
}

#[test]
fn svg_paints_resolve_in_css_groups_and_fallbacks() {
    let mut h = host();
    let r = write_icon(
        &mut h,
        "<svg width=\"60\" height=\"10\" style=\"color: #ff0000\">\
         <style>.a { fill: var(--ink) }</style>\
         <rect class=\"a\" width=\"5\" height=\"5\"/>\
         <g color=\"var(--ink)\"><rect x=\"10\" width=\"5\" height=\"5\" fill=\"currentColor\"/></g>\
         <g color=\"currentColor\"><rect x=\"20\" width=\"5\" height=\"5\" fill=\"currentColor\"/></g>\
         <rect x=\"30\" width=\"5\" height=\"5\" fill=\"var(--nope, #00ff00)\"/>\
         <rect x=\"40\" width=\"5\" height=\"5\" fill=\"var(--nope, var(--ink))\"/>\
         </svg>",
    );
    assert!(r.get("warnings").is_none(), "{r}");
    let p = paths(&h);
    let fills: Vec<_> = (p.iter())
        .map(|n| (n.style.fill(), n.tokens.contains_key(&TokenProp::Fill)))
        .collect();
    let red = Some(Color::rgb(0xff, 0, 0));
    assert_eq!(
        fills,
        [
            (Some(LIGHT), true),
            (Some(LIGHT), true),
            (red, false),
            (Some(Color::rgb(0, 0xff, 0)), false),
            (Some(LIGHT), true),
        ]
    );
}

#[test]
fn unknown_svg_tokens_warn_and_keep_the_shape() {
    let mut h = host();
    let r = write_icon(
        &mut h,
        "<svg width=\"24\" height=\"24\" style=\"color: #ff0000\" fill=\"none\">\
         <path d=\"M0 0h9\" stroke=\"var(--nope)\"/><path d=\"M0 9h9\" stroke=\"var(--line)\"/></svg>",
    );
    let warnings = r["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 2, "{r}");
    assert!(warnings[0].as_str().unwrap().contains("var(--nope)"), "{r}");
    let strokes: Vec<_> = paths(&h).iter().map(|n| n.style.stroke).collect();
    assert_eq!(strokes, [Some(Color::rgb(0xff, 0, 0)); 2]);
}

#[test]
fn translucent_svg_paints_bind_when_the_layer_can_hold_their_opacity() {
    let mut h = host();
    let r = write_icon(
        &mut h,
        "<svg width=\"40\" height=\"10\">\
         <rect width=\"5\" height=\"5\" fill=\"var(--glass)\"/>\
         <rect x=\"10\" width=\"5\" height=\"5\" fill=\"var(--ink)\" fill-opacity=\"0.5\"/>\
         <rect x=\"20\" width=\"5\" height=\"5\" fill=\"var(--ink)\" fill-opacity=\"0.5\" stroke=\"var(--ink)\"/>\
         </svg>",
    );
    let half = Color::rgba(0x10, 0x10, 0x10, 0x80);
    let p = paths(&h);
    let fills: Vec<_> = (p.iter())
        .map(|n| {
            let bound = n.tokens.contains_key(&TokenProp::Fill);
            (n.style.fill().unwrap(), n.style.opacity, bound)
        })
        .collect();
    assert_eq!(
        fills,
        [(half, 1.0, true), (LIGHT, 0.5, true), (half, 1.0, false)]
    );
    assert!(p[2].tokens.contains_key(&TokenProp::Stroke));
    assert_eq!(r["warnings"].as_array().unwrap().len(), 1, "{r}");
}

#[test]
fn gradient_stops_take_the_tokens_color_and_warn() {
    let mut h = host();
    let r = write_icon(
        &mut h,
        "<svg width=\"10\" height=\"10\"><defs><linearGradient id=\"g\">\
         <stop stop-color=\"var(--ink)\"/><stop offset=\"1\" stop-color=\"#ff0000\"/></linearGradient></defs>\
         <rect width=\"5\" height=\"5\" fill=\"url(#g)\"/></svg>",
    );
    let p = paths(&h);
    assert_eq!(p[0].style.fills[0].stops().unwrap()[0].color, LIGHT);
    assert!(p[0].tokens.is_empty());
    assert_eq!(r["warnings"].as_array().unwrap().len(), 1, "{r}");
}

#[test]
fn svg_view_box_scales_and_offsets_the_icon() {
    let arrow = "<path d=\"M4 4h16\"/>";
    for (size, view_box, path) in [
        ("width=\"48\" height=\"48\"", "0 0 24 24", arrow),
        ("style=\"width: 48px; height: 48px\"", "0 0 24 24", arrow),
        (
            "width=\"48\" height=\"48\"",
            "10 10 24 24",
            "<path d=\"M14 14h16\"/>",
        ),
    ] {
        let mut h = host();
        let html = format!(
            "<svg {size} viewBox=\"{view_box}\" fill=\"none\" stroke=\"#000\" stroke-width=\"2\">{path}</svg>"
        );
        let r = write_icon(&mut h, &html);
        let frame = h.ed.doc.world_rect(node(&r["createdNodeIds"][0])).unwrap();
        let p = paths(&h)[0];
        let line = h.ed.doc.world_rect(p.id).unwrap();
        assert_eq!((frame.w, frame.h), (48.0, 48.0), "{html}");
        assert_eq!(p.style.stroke_width, 4.0, "{html}");
        assert_eq!((line.x - frame.x, line.y - frame.y), (8.0, 8.0), "{html}");
        assert_eq!(line.w, 32.0, "{html}");
    }
}

#[test]
fn get_jsx_prints_the_token_a_vector_color_follows() {
    let mut h = host();
    let r = write_icon(
        &mut h,
        "<div style=\"display: flex\"><svg width=\"24\" height=\"24\" fill=\"none\" stroke=\"var(--ink)\">\
         <path d=\"M5 12h14\"/></svg><svg width=\"24\" height=\"24\" fill=\"var(--ink)\">\
         <rect width=\"5\" height=\"5\"/></svg><svg width=\"24\" height=\"24\" fill=\"#ff0000\">\
         <rect width=\"5\" height=\"5\"/></svg></div>",
    );
    let jsx = call(&mut h, "get_jsx", json!({"nodeId": r["createdNodeIds"][0]}));
    let jsx = jsx.as_str().unwrap();
    assert!(jsx.contains("stroke=\"var(--ink)\""), "{jsx}");
    assert!(jsx.contains("fill=\"var(--ink)\""), "{jsx}");
    assert!(jsx.contains("fill=\"#ff0000\""), "{jsx}");

    let mut h = host();
    let r = write_icon(&mut h, jsx);
    assert!(r.get("warnings").is_none(), "{r}");
    let colors = |h: &exec::SessionHost| {
        let p = paths(h);
        (p[0].style.stroke.unwrap(), p[1].style.fill().unwrap())
    };
    assert_eq!(colors(&h), (LIGHT, LIGHT));
    call(
        &mut h,
        "update_styles",
        json!({"updates": [{"nodeIds": [r["createdNodeIds"][0]], "styles": {"mode": "Dark"}}]}),
    );
    assert_eq!(colors(&h), (DARK, DARK));
}

#[test]
fn get_jsx_keeps_equal_vector_colors_on_their_own_tokens() {
    let mut h = host();
    call(
        &mut h,
        "create_tokens",
        json!({"tokens": [
            {"type": "color", "name": "--ink", "value": "#101010", "modes": {"Dark": "#fafafa"}},
            {"type": "color", "name": "--edge", "value": "#101010", "modes": {"Dark": "#ff0000"}},
        ]}),
    );
    let rect = |paint: &str| {
        format!("<svg width=\"24\" height=\"24\" {paint}><rect width=\"5\" height=\"5\"/></svg>")
    };
    let html = format!(
        "<div style=\"display: flex\">{}{}</div>",
        rect("fill=\"var(--ink)\" stroke=\"var(--edge)\""),
        rect("fill=\"var(--ink)\" stroke=\"#101010\""),
    );
    let r = call(
        &mut h,
        "write_html",
        json!({"targetNodeId": "root", "mode": "insert-children", "html": html}),
    );
    let jsx = call(&mut h, "get_jsx", json!({"nodeId": r["createdNodeIds"][0]}));
    let jsx = jsx.as_str().unwrap();
    for (attr, n) in [
        ("fill=\"var(--ink)\"", 2),
        ("stroke=\"var(--edge)\"", 1),
        ("stroke=\"#101010\"", 1),
    ] {
        assert_eq!(jsx.matches(attr).count(), n, "{attr} in {jsx}");
    }

    // An arrow doesn't draw its fill, so a head in the stroke color follows the stroke.
    let arrow = call(
        &mut h,
        "create_shape",
        json!({"type": "arrow", "points": [[0, 0], [100, 0]], "endHead": "triangle",
               "styles": {"stroke": "var(--edge)", "backgroundColor": "#101010"}}),
    );
    let jsx = call(&mut h, "get_jsx", json!({"nodeId": arrow["id"]}));
    let jsx = jsx.as_str().unwrap();
    assert!(jsx.contains("fill=\"var(--edge)\""), "{jsx}");
    assert!(!jsx.contains("#101010"), "{jsx}");
}

#[test]
fn text_follows_the_token_on_the_color_it_inherits() {
    let mut h = host();
    write_icon(
        &mut h,
        "<div style=\"color: var(--ink); padding: 8px\"><p>Bound</p><p style=\"color: #101010\">Plain</p></div>",
    );
    let bound = |name: &str| {
        let n = h.ed.doc.nodes.values().find(|n| n.name == name).unwrap();
        n.tokens.contains_key(&TokenProp::Fill)
    };
    assert!(bound("Bound"));
    assert!(!bound("Plain"));
}
