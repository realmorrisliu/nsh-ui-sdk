use serde_json::{Value, json};

/// Returns standard MCP tool JSON schemas for `nsh_snapshot`, `nsh_query`, and `nsh_act`
/// matching the `nsh-agent/0.2` protocol.
pub fn mcp_tool_definitions() -> Value {
    json!([
        {
            "name": "nsh_snapshot",
            "description": "Capture a semantic snapshot of visible UI controls in the NSH application.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "section": {
                        "type": "string",
                        "description": "Optional case-insensitive substring filter matched against AgentComponent.section."
                    },
                    "includeOffPage": {
                        "type": "boolean",
                        "default": true,
                        "description": "When false, excludes retained offPage: true entries."
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "nsh_query",
            "description": "Query semantic UI controls by component/section/text, or search uncapped items inside a control using `within`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "within": {
                        "type": "string",
                        "description": "Target component ref or accessible label to search its full uncapped items list."
                    },
                    "text": {
                        "type": "string",
                        "description": "Case-insensitive substring query against component metadata or items when `within` is set."
                    },
                    "component": {
                        "type": "string",
                        "description": "Case-insensitive exact match against component kind (e.g. 'tabs', 'combobox')."
                    },
                    "section": {
                        "type": "string",
                        "description": "Case-insensitive substring match against AgentComponent.section."
                    },
                    "includeOffPage": {
                        "type": "boolean",
                        "default": true,
                        "description": "When false, excludes retained offPage: true entries."
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "nsh_act",
            "description": "Execute one or more semantic UI actions sequentially with guardrails, synonyms, and automatic offPage revealer expansion.",
            "inputSchema": {
                "type": "object",
                "required": ["steps"],
                "properties": {
                    "steps": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "required": ["ref", "action"],
                            "properties": {
                                "ref": {
                                    "type": "string",
                                    "description": "Target component ref (e.g. 'c2') or accessible label."
                                },
                                "action": {
                                    "type": "string",
                                    "description": "Canonical action name (e.g. 'setValue', 'setOpen') or synonym ('open', 'close', 'show', 'hide', 'toggle', 'select')."
                                },
                                "args": {
                                    "type": "array",
                                    "default": [],
                                    "description": "Optional positional arguments passed to the action."
                                }
                            },
                            "additionalProperties": false
                        }
                    }
                },
                "additionalProperties": false
            }
        }
    ])
}
