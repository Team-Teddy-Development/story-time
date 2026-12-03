//! ST-233 spike: interactive views through the MCP Apps extension (`io.modelcontextprotocol/ui`).
//!
//! A view is a `ui://` resource of MIME type [`MIME`]: one self-contained HTML document that a
//! host renders in a sandboxed iframe and feeds the result of the tool that names it. The tool
//! names its view in `_meta.ui.resourceUri`. A host without the extension ignores that `_meta`
//! and reads the same text and structured content as before, so a view only ever adds to a
//! result.
//!
//! Each view is one row of [`VIEWS`]; adding a view for another tool is a new row and an HTML
//! file, with no change to the protocol layer.

use super::{rpc, RpcError};
use serde_json::{json, Map, Value};

/// The id of the MCP Apps extension, which the server declares under `capabilities.extensions`.
/// Claude Desktop renders no view of a server that does not declare it.
pub(super) const EXTENSION: &str = "io.modelcontextprotocol/ui";

/// The MIME type of an MCP Apps view.
pub(super) const MIME: &str = "text/html;profile=mcp-app";

/// One view: the resource a host reads and the tools whose results it renders.
pub(super) struct View {
    pub uri: &'static str,
    name: &'static str,
    title: &'static str,
    description: &'static str,
    html: &'static str,
    tools: &'static [&'static str],
}

pub(super) const VIEWS: [View; 1] = [View {
    uri: "ui://story-time/story-card.html",
    name: "story-card",
    title: "Story card",
    description: "One story as a card: status, size, criteria progress, dependencies and sections.",
    html: include_str!("apps/story-card.html"),
    tools: &["story_show"],
}];

/// The view that renders the results of `tool`, if one does.
pub(super) fn view_of(tool: &str) -> Option<&'static View> {
    VIEWS.iter().find(|view| view.tools.contains(&tool))
}

/// The `_meta` a tool description carries to name its view. The flat `ui/resourceUri` key is
/// the spelling of the first MCP Apps drafts, which some hosts still read.
/// The tool is visible to the model and to the view, which calls it back for a dependency.
pub(super) fn tool_meta(view: &View) -> Value {
    json!({
        "ui": {"resourceUri": view.uri, "visibility": ["model", "app"]},
        "ui/resourceUri": view.uri,
    })
}

/// The `_meta` of a successful result of a tool with a view: the same URI in both spellings.
pub(super) fn result_meta(view: &View) -> Value {
    json!({"ui": {"resourceUri": view.uri}, "ui/resourceUri": view.uri})
}

/// The result of `resources/list`.
pub(super) fn list() -> Value {
    let resources: Vec<Value> = VIEWS
        .iter()
        .map(|view| {
            json!({
                "uri": view.uri,
                "name": view.name,
                "title": view.title,
                "description": view.description,
                "mimeType": MIME,
            })
        })
        .collect();
    json!({ "resources": resources })
}

/// The result of `resources/templates/list`: the views have fixed URIs.
pub(super) fn templates() -> Value {
    json!({"resourceTemplates": []})
}

/// The result of `resources/read`. A view asks the host for no network: its CSP lists no
/// connect or resource domain, and it reaches story-time only through the host's `tools/call`.
pub(super) fn read(params: &Map<String, Value>) -> Result<Value, RpcError> {
    let uri = params
        .get("uri")
        .and_then(Value::as_str)
        .ok_or_else(|| rpc(-32602, "resources/read needs a uri"))?;
    let view = VIEWS
        .iter()
        .find(|view| view.uri == uri)
        .ok_or_else(|| RpcError {
            code: -32002,
            message: "Resource not found".into(),
            data: Some(json!({ "uri": uri })),
        })?;
    Ok(json!({"contents": [{
        "uri": view.uri,
        "mimeType": MIME,
        "text": view.html,
        "_meta": {"ui": {
            "prefersBorder": true,
            "csp": {"connectDomains": [], "resourceDomains": []},
        }},
    }]}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_view_has_a_unique_ui_uri_and_names_a_tool() {
        let mut uris: Vec<&str> = VIEWS.iter().map(|v| v.uri).collect();
        uris.sort_unstable();
        uris.dedup();
        assert_eq!(uris.len(), VIEWS.len());
        for view in &VIEWS {
            assert!(view.uri.starts_with("ui://story-time/"), "{}", view.uri);
            assert!(!view.tools.is_empty(), "{} renders no tool", view.uri);
        }
    }

    #[test]
    fn a_tool_without_a_view_has_none() {
        assert_eq!(view_of("story_show").map(|v| v.uri), Some(VIEWS[0].uri));
        assert!(view_of("story_update").is_none());
    }
}
