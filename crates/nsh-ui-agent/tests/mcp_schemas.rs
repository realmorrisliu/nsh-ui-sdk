#![cfg(feature = "mcp")]

use nsh_ui_agent::mcp_tool_definitions;

#[test]
fn mcp_tool_definitions_expose_snapshot_query_act() {
    let defs = mcp_tool_definitions();
    let tools = defs
        .as_array()
        .expect("tool definitions should be an array");
    assert_eq!(tools.len(), 3);

    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["nsh_snapshot", "nsh_query", "nsh_act"]);

    for tool in tools {
        assert!(tool["description"].is_string());
        assert_eq!(tool["inputSchema"]["type"], "object");
    }

    let act_tool = &tools[2];
    assert_eq!(
        act_tool["inputSchema"]["required"],
        serde_json::json!(["steps"])
    );
}
