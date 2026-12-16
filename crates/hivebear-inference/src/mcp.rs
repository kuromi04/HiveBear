//! Real Model Context Protocol (MCP) JSON-RPC 2.0 client (HTTP + Stdio).

use crate::types::ToolDefinition;
use hivebear_core::mcp::{McpServerConfig, McpToolInfo, McpTransport};
use serde_json::{json, Value};

#[cfg(not(target_arch = "wasm32"))]
async fn rpc_http(
    url: &str,
    headers: &std::collections::HashMap<String, String>,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;

    let mut req = client
        .post(url)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream");
    for (k, v) in headers {
        req = req.header(k.as_str(), v.as_str());
    }

    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
        "params": params,
    });

    let resp = req
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("MCP HTTP error: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("MCP HTTP status {}", resp.status()));
    }
    let text = resp.text().await.map_err(|e| e.to_string())?;
    // Support both plain JSON and SSE `data: {...}` responses
    let json_val: Value = if let Some(line) = text.lines().find(|l| l.starts_with("data:")) {
        serde_json::from_str(line.trim_start_matches("data:").trim())
            .map_err(|e| format!("Invalid MCP SSE JSON: {e}"))?
    } else {
        serde_json::from_str(&text).map_err(|e| format!("Invalid MCP JSON: {e}"))?
    };

    if let Some(err) = json_val.get("error") {
        return Err(format!("MCP error: {err}"));
    }
    Ok(json_val.get("result").cloned().unwrap_or(Value::Null))
}

#[cfg(not(target_arch = "wasm32"))]
async fn rpc_stdio(
    command: &str,
    args: &[String],
    method: &str,
    params: Value,
) -> Result<Value, String> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::process::Command;

    let mut child = Command::new(command)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to spawn MCP stdio '{}': {e}", command))?;

    let mut stdin = child.stdin.take().ok_or("Missing stdin")?;
    let stdout = child.stdout.take().ok_or("Missing stdout")?;

    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 0,
        "method": "initialize",
        "params": {
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "hivebear", "version": env!("CARGO_PKG_VERSION") }
        }
    });
    let call_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
        "params": params,
    });

    stdin
        .write_all(format!("{init_req}\n{call_req}\n").as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    stdin.flush().await.map_err(|e| e.to_string())?;
    drop(stdin);

    let mut reader = BufReader::new(stdout).lines();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(12);
    let mut result_val = None;

    while tokio::time::Instant::now() < deadline {
        let Ok(line_res) =
            tokio::time::timeout(std::time::Duration::from_secs(5), reader.next_line()).await
        else {
            break;
        };
        let Ok(Some(line)) = line_res else {
            break;
        };
        if let Ok(v) = serde_json::from_str::<Value>(&line) {
            if v.get("id").and_then(|x| x.as_i64()) == Some(1) {
                if let Some(err) = v.get("error") {
                    let _ = child.kill().await;
                    return Err(format!("MCP stdio error: {err}"));
                }
                result_val = Some(v.get("result").cloned().unwrap_or(Value::Null));
                break;
            }
        }
    }

    let _ = child.kill().await;
    result_val.ok_or_else(|| "MCP stdio server did not respond in time".to_string())
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn list_server_tools(server: &McpServerConfig) -> Result<Vec<McpToolInfo>, String> {
    let result = match &server.transport {
        McpTransport::HttpPost { url, headers } => {
            rpc_http(url, headers, "tools/list", json!({})).await?
        }
        McpTransport::Stdio { command, args } => {
            rpc_stdio(command, args, "tools/list", json!({})).await?
        }
    };

    let arr = result["tools"].as_array().cloned().unwrap_or_default();
    let tools = arr
        .into_iter()
        .filter_map(|t| {
            let name = t["name"].as_str()?.to_string();
            Some(McpToolInfo {
                server_id: server.id.clone(),
                server_name: server.name.clone(),
                name,
                description: t["description"].as_str().unwrap_or("").to_string(),
                input_schema: t.get("inputSchema").cloned().unwrap_or_else(|| json!({})),
            })
        })
        .collect();
    Ok(tools)
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn call_server_tool(
    server: &McpServerConfig,
    tool_name: &str,
    arguments: Value,
) -> Result<String, String> {
    let result = match &server.transport {
        McpTransport::HttpPost { url, headers } => {
            rpc_http(
                url,
                headers,
                "tools/call",
                json!({ "name": tool_name, "arguments": arguments }),
            )
            .await?
        }
        McpTransport::Stdio { command, args } => {
            rpc_stdio(
                command,
                args,
                "tools/call",
                json!({ "name": tool_name, "arguments": arguments }),
            )
            .await?
        }
    };

    if let Some(content) = result["content"].as_array() {
        let joined: Vec<String> = content
            .iter()
            .filter_map(|c| c["text"].as_str().map(|s| s.to_string()))
            .collect();
        if !joined.is_empty() {
            return Ok(joined.join("\n"));
        }
    }
    Ok(serde_json::to_string_pretty(&result).unwrap_or_else(|_| result.to_string()))
}

pub fn to_tool_definitions(tools: &[McpToolInfo]) -> Vec<ToolDefinition> {
    tools
        .iter()
        .map(|t| ToolDefinition {
            name: t.name.clone(),
            description: t.description.clone(),
            input_schema: t.input_schema.clone(),
        })
        .collect()
}
