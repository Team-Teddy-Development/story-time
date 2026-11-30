//! ST-148: a hosted client validates each tool result against the output schema it loaded
//! when its session started. If an output object schema sets `additionalProperties: false`,
//! every later additive field (ST-141 added `org` to `story_repos`) breaks every older
//! session. Output object schemas therefore stay open; input schemas stay closed, so an
//! unknown argument is still refused.
use super::{graph, home, Tool, REGISTRY_TOOLS, TOOLS};
use serde_json::Value;

fn every_tool() -> impl Iterator<Item = &'static Tool> {
    TOOLS
        .iter()
        .chain(REGISTRY_TOOLS.iter())
        .chain(graph::TOOLS.iter())
        .chain(home::TOOLS.iter())
}

/// JSON pointers of every subschema that refuses unknown properties.
fn closed_objects(schema: &Value, at: &str, found: &mut Vec<String>) {
    match schema {
        Value::Object(map) => {
            if map.get("additionalProperties") == Some(&Value::Bool(false)) {
                found.push(at.to_owned());
            }
            for (key, sub) in map {
                closed_objects(sub, &format!("{at}/{key}"), found);
            }
        }
        Value::Array(items) => {
            for (i, sub) in items.iter().enumerate() {
                closed_objects(sub, &format!("{at}/{i}"), found);
            }
        }
        _ => {}
    }
}

#[test]
fn closed_objects_finds_nested_false_only() {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "a": {"type": "object", "additionalProperties": false},
            "b": {"type": "object", "additionalProperties": {"type": "string"}},
            "c": {"type": "array", "items": {"additionalProperties": false}},
        },
    });
    let mut found = Vec::new();
    closed_objects(&schema, "", &mut found);
    assert_eq!(found, ["/properties/a", "/properties/c/items"]);
}

#[test]
fn no_output_schema_refuses_an_added_field() {
    let mut closed = Vec::new();
    for tool in every_tool() {
        for registry in [false, true] {
            let described = tool.describe(registry);
            let at = format!("{} (registry {registry}) outputSchema", tool.name);
            closed_objects(&described["outputSchema"], &at, &mut closed);
        }
    }
    assert!(
        closed.is_empty(),
        "output schemas must allow additional properties:\n{}",
        closed.join("\n")
    );
}

#[test]
fn every_input_schema_still_refuses_an_unknown_argument() {
    for tool in every_tool() {
        for registry in [false, true] {
            let described = tool.describe(registry);
            assert_eq!(
                described["inputSchema"]["additionalProperties"],
                Value::Bool(false),
                "{} (registry {registry})",
                tool.name
            );
        }
    }
}
