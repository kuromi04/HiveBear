use crate::error::CmdResult;
use crate::state::AppState;
use hivebear_core::mcp::{load_mcp_servers, save_mcp_servers, McpServerConfig, McpToolInfo};
use tauri::State;

#[tauri::command]
pub fn list_mcp_servers(state: State<'_, AppState>) -> CmdResult<Vec<McpServerConfig>> {
    Ok(load_mcp_servers(&state.paths.data_dir))
}

#[tauri::command]
pub fn save_mcp_server(
    state: State<'_, AppState>,
    server: McpServerConfig,
) -> CmdResult<Vec<McpServerConfig>> {
    if server.id.trim().is_empty() || server.name.trim().is_empty() {
        return Err("ID y nombre del servidor MCP son obligatorios.".into());
    }
    let mut servers = load_mcp_servers(&state.paths.data_dir);
    servers.retain(|s| s.id != server.id);
    servers.push(server);
    save_mcp_servers(&state.paths.data_dir, &servers)?;
    Ok(servers)
}

#[tauri::command]
pub fn remove_mcp_server(
    state: State<'_, AppState>,
    server_id: String,
) -> CmdResult<Vec<McpServerConfig>> {
    let mut servers = load_mcp_servers(&state.paths.data_dir);
    servers.retain(|s| s.id != server_id);
    save_mcp_servers(&state.paths.data_dir, &servers)?;
    Ok(servers)
}

#[tauri::command]
pub async fn test_mcp_server(
    state: State<'_, AppState>,
    server_id: String,
) -> CmdResult<Vec<McpToolInfo>> {
    let servers = load_mcp_servers(&state.paths.data_dir);
    let server = servers
        .into_iter()
        .find(|s| s.id == server_id)
        .ok_or_else(|| format!("Servidor MCP '{server_id}' no encontrado."))?;
    hivebear_inference::mcp::list_server_tools(&server).await
}

#[tauri::command]
pub async fn connect_cloud_model(
    state: State<'_, AppState>,
    model_spec: String,
    api_key: Option<String>,
) -> CmdResult<crate::commands::inference::LoadedModel> {
    let clean_spec = model_spec.trim().to_string();
    if !clean_spec.contains('/') {
        return Err("Formato requerido: proveedor/modelo (ej. openai/gpt-4o-mini, gemini/gemini-2.5-flash, groq/llama-3.3-70b-versatile).".into());
    }
    let (prefix, _) = clean_spec.split_once('/').unwrap();
    if let Some(key) = api_key
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
    {
        if let Some(provider) = hivebear_inference::engine::cloud::registry::find_builtin(prefix) {
            std::env::set_var(provider.env_var, &key);
        }
        let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.cloud.api_keys.insert(prefix.to_string(), key);
        let _ = cfg.save_to(&state.paths.config_file);
    }

    let handle = state
        .orchestrator
        .load_cloud(&clean_spec)
        .await
        .map_err(|e| format!("No se pudo conectar el modelo Cloud '{clean_spec}': {e}"))?;

    Ok(crate::commands::inference::LoadedModel {
        handle_id: handle.id,
        model_path: handle.model_path.display().to_string(),
        engine: format!("{:?}", handle.engine),
    })
}
