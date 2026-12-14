use super::{page_id, tool};
use serde_json::{Value, json};

pub(super) fn definitions() -> Vec<Value> {
    let ids = |d: &str| json!({"type": "array", "items": {"type": "string"}, "description": d});
    vec![
        tool(
            "create_component",
            "Makes a main component from layers. One frame becomes the component in place; \
             anything else is wrapped in a new component frame. The layers must share a parent. \
             Place instances with <x-sketch-instance component=\"Name\"/> in write_html, on any \
             page; editing the main updates every instance. properties binds layers to text and \
             boolean properties, and variant makes same-named mains one component with variants; \
             instances set both by name. publish_design_system publishes the file's \
             components to other projects. Returns componentId, name, wrapped (whether a new \
             frame was made), properties and variant.",
            json!({
                "nodeIds": ids("The layers to make into one component. Make one call per component. Pass a main alone to change its name, properties or variant."),
                "name": {"type": "string", "description": "The component's name, e.g. \"Button\". Defaults to the frame's name, or \"Component N\" for a new frame. Variants share one name."},
                "properties": {
                    "type": "object",
                    "description": "Properties instances set by name, e.g. {\"label\": {\"type\": \"text\", \"layer\": \"Label\"}, \"icon\": {\"type\": \"boolean\", \"layer\": \"Icon\"}}. A text property sets a text layer's text; a boolean shows or hides a layer. layer is a layer's name or id inside the component, or a list of them. null removes a property. Names are letters, digits, _ and -.",
                    "additionalProperties": {"type": ["object", "null"]},
                },
                "variant": {
                    "type": "object",
                    "description": "This main's values in its component's variants, e.g. {\"variant\": \"secondary\", \"state\": \"default\"}. Mains with the same name and variant values form one component; the first one made is the default. {} makes it a plain component again.",
                    "additionalProperties": {"type": "string"},
                },
                "pageId": page_id(),
            }),
            &["nodeIds"],
            false,
        ),
        tool(
            "detach_instances",
            "Detaches instances into plain layers that keep their look and stop following the \
             main. Pass instance roots (get_node_info shows instanceOf); a layer inside an \
             instance is skipped, with the id of its instance. Returns detached and skipped ids.",
            json!({
                "nodeIds": ids("Instance ids."),
                "pageId": page_id(),
            }),
            &["nodeIds"],
            false,
        ),
        tool(
            "set_instance_properties",
            "Sets component properties on placed instances by name: text, booleans and variants \
             (get_node_info lists an instance's properties). A new variant value swaps the \
             instance to that variant; it keeps its position, any size it set, and the text \
             and booleans it had set. A name or value the component lacks fails the call and changes \
             nothing. Returns each instance's component and property values.",
            json!({
                "nodeIds": ids("Instance ids."),
                "properties": {
                    "type": "object",
                    "description": "Values by property name, e.g. {\"variant\": \"secondary\", \"label\": \"Save\", \"icon\": false}.",
                    "additionalProperties": {"type": ["string", "boolean", "number"]},
                },
                "pageId": page_id(),
            }),
            &["nodeIds", "properties"],
            false,
        ),
        tool(
            "get_component_revisions",
            "Lists a main component's revisions, newest first. Every edit to a main, by the \
             user or an agent, saves one: each agent call makes its own, and the user's edits \
             within 30 s share one. They are saved with the project. Each has id, time (Unix \
             ms), ago, author (user, agent or unknown), agent (the client's name), summary \
             (the edits it holds), layers and current (the main looks like it now). The \
             oldest, by unknown, is how the main looked before its first recorded edit.",
            json!({
                "nodeId": {"type": "string", "description": "The main component's id."},
                "pageId": page_id(),
            }),
            &["nodeId"],
            true,
        ),
        tool(
            "restore_component_revision",
            "Puts a main component back as one of its revisions left it, as one undo step. \
             The main keeps its place on the page, every instance updates and keeps its \
             overrides, and the restore is saved as a new revision, so it can be undone or \
             restored past. Returns componentId, restored, revisionId (the new latest \
             revision), changed (false when the main already looked like that revision) and \
             instanceCount.",
            json!({
                "nodeId": {"type": "string", "description": "The main component's id."},
                "revisionId": {"type": "integer", "description": "A revision id from get_component_revisions."},
                "pageId": page_id(),
            }),
            &["nodeId", "revisionId"],
            false,
        ),
        tool(
            "reset_overrides",
            "Resets overrides so the layers and everything inside them follow the main again. \
             Pass an instance to reset all of it, or a layer inside one to reset only that \
             layer. get_node_info lists a layer's overrides. Returns what was cleared on each \
             node.",
            json!({
                "nodeIds": ids("Instances, or layers inside instances."),
                "pageId": page_id(),
            }),
            &["nodeIds"],
            false,
        ),
    ]
}
