use crate::ipc::{send_command, IpcCommand};
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};

pub fn mcp_tool_definitions() -> Value {
    json!([
        {
            "name": "take_screenshot",
            "description": "Capture the current active Wayland/Hyprland desktop output as a JPEG image.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "draw_annotations",
            "description": "Draw visual annotations on the click-through desktop overlay. Pass an array of items with type highlight|arrow|circle|underline|text|path.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "items": {
                        "type": "array",
                        "description": "Annotation objects (e.g. {type:'highlight',x:100,y:100,w:200,h:60,color:'cyan',label:'Here'})",
                        "items": { "type": "object" }
                    }
                },
                "required": ["items"]
            }
        },
        {
            "name": "clear_annotations",
            "description": "Clear all drawings and AI cursor visuals from the desktop overlay.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "mouse_move",
            "description": "Move the virtual pointer to logical screen coordinates (x, y).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "x": { "type": "integer" },
                    "y": { "type": "integer" }
                },
                "required": ["x", "y"]
            }
        },
        {
            "name": "mouse_click",
            "description": "Click at (x, y) using left|right|middle button and restore user cursor afterwards.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "x": { "type": "integer" },
                    "y": { "type": "integer" },
                    "button": { "type": "string", "enum": ["left", "right", "middle"] }
                },
                "required": ["x", "y"]
            }
        },
        {
            "name": "mouse_double_click",
            "description": "Double-click at (x, y).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "x": { "type": "integer" },
                    "y": { "type": "integer" }
                },
                "required": ["x", "y"]
            }
        },
        {
            "name": "mouse_drag",
            "description": "Drag from (x1, y1) to (x2, y2).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "x1": { "type": "integer" },
                    "y1": { "type": "integer" },
                    "x2": { "type": "integer" },
                    "y2": { "type": "integer" }
                },
                "required": ["x1", "y1", "x2", "y2"]
            }
        },
        {
            "name": "mouse_scroll",
            "description": "Scroll vertically at (x, y) by dy steps (positive scrolls down).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "x": { "type": "integer" },
                    "y": { "type": "integer" },
                    "dy": { "type": "number" }
                },
                "required": ["x", "y", "dy"]
            }
        },
        {
            "name": "type_text",
            "description": "Type text into the focused window (supports ASCII and Unicode/Cyrillic via Wayland clipboard).",
            "inputSchema": {
                "type": "object",
                "properties": { "text": { "type": "string" } },
                "required": ["text"]
            }
        },
        {
            "name": "key_press",
            "description": "Press a key combo such as 'Enter', 'Escape', 'Ctrl+L', 'Super+Tab'.",
            "inputSchema": {
                "type": "object",
                "properties": { "combo": { "type": "string" } },
                "required": ["combo"]
            }
        },
        {
            "name": "list_windows",
            "description": "List open Hyprland windows (id, title, app_id, workspace, focused, minimized).",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "focus_window",
            "description": "Focus a window matching query (id, title, or app_id substring).",
            "inputSchema": {
                "type": "object",
                "properties": { "query": { "type": "string" } },
                "required": ["query"]
            }
        },
        {
            "name": "launch_app",
            "description": "Launch a desktop application by desktop_id or name.",
            "inputSchema": {
                "type": "object",
                "properties": { "name": { "type": "string" } },
                "required": ["name"]
            }
        }
    ])
}

pub fn handle_mcp_request(
    req: &Value,
    call_tool: impl FnOnce(&str, Value) -> Result<Value, String>,
) -> Option<Value> {
    let id = req.get("id")?.clone();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

    let resp = match method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {
                    "tools": {}
                },
                "serverInfo": {
                    "name": "strawhat",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        }),
        "ping" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {}
        }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "tools": mcp_tool_definitions()
            }
        }),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match call_tool(name, args) {
                Ok(data) => {
                    let content = if name == "take_screenshot" {
                        let b64 = data
                            .get("image_jpeg_b64")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let w = data.get("width").and_then(Value::as_u64).unwrap_or(0);
                        let h = data.get("height").and_then(Value::as_u64).unwrap_or(0);
                        json!([
                            { "type": "image", "data": b64, "mimeType": "image/jpeg" },
                            { "type": "text", "text": format!("Captured {w}x{h}") }
                        ])
                    } else {
                        let txt = serde_json::to_string(&data).unwrap_or_else(|_| "ok".to_string());
                        json!([{ "type": "text", "text": txt }])
                    };
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "content": content, "isError": false }
                    })
                }
                Err(e) => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": e }],
                        "isError": true
                    }
                }),
            }
        }
        other => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": format!("method not found: {other}") }
        }),
    };
    Some(resp)
}

pub fn run_mcp_stdio_server() -> Result<(), String> {
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if let Some(resp) = handle_mcp_request(&req, |name, args| {
            let ipc_resp = send_command(&IpcCommand::AiTool {
                name: name.to_string(),
                args,
            })?;
            if ipc_resp.ok {
                Ok(ipc_resp
                    .data
                    .unwrap_or_else(|| json!({ "message": ipc_resp.message.unwrap_or_default() })))
            } else {
                Err(ipc_resp
                    .message
                    .unwrap_or_else(|| "tool execution failed".to_string()))
            }
        }) {
            let serialized =
                serde_json::to_string(&resp).map_err(|e| format!("serialize mcp resp: {e}"))?;
            stdout
                .write_all(serialized.as_bytes())
                .and_then(|()| stdout.write_all(b"\n"))
                .and_then(|()| stdout.flush())
                .map_err(|e| format!("write mcp stdout: {e}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_mcp_initialize_list_and_tool_calls() {
        let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
        let r1 = handle_mcp_request(&init, |_, _| Ok(json!({}))).unwrap();
        assert_eq!(r1["result"]["serverInfo"]["name"], "strawhat");

        let notif = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
        assert!(handle_mcp_request(&notif, |_, _| Ok(json!({}))).is_none());

        let list = json!({"jsonrpc":"2.0","id":2,"method":"tools/list"});
        let r2 = handle_mcp_request(&list, |_, _| Ok(json!({}))).unwrap();
        let tools = r2["result"]["tools"].as_array().unwrap();
        assert!(tools.iter().any(|t| t["name"] == "take_screenshot"));
        assert!(tools.iter().any(|t| t["name"] == "draw_annotations"));
        assert!(tools.iter().any(|t| t["name"] == "mouse_click"));

        let call = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_windows","arguments":{}}});
        let r3 = handle_mcp_request(&call, |n, _| {
            assert_eq!(n, "list_windows");
            Ok(json!({"windows": []}))
        })
        .unwrap();
        assert_eq!(r3["result"]["isError"], false);

        let shot = json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"take_screenshot","arguments":{}}});
        let r4 = handle_mcp_request(&shot, |_, _| {
            Ok(json!({"image_jpeg_b64": "YWJj", "width": 1280, "height": 800}))
        })
        .unwrap();
        assert_eq!(r4["result"]["content"][0]["type"], "image");
        assert_eq!(r4["result"]["content"][0]["data"], "YWJj");
    }
}
