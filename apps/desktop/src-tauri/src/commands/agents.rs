use crate::error::CmdResult;
use crate::state::AppState;
use hivebear_core::agents::{builtin_agents, AgentProfile};
use std::collections::HashMap;
use std::path::Path;
use tauri::State;

fn load_local_agents(data_dir: &Path) -> Vec<AgentProfile> {
    let path = data_dir.join("custom_agents.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn save_local_agents(data_dir: &Path, agents: &[AgentProfile]) -> CmdResult<()> {
    let path = data_dir.join("custom_agents.json");
    let json = serde_json::to_string_pretty(agents).map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| format!("Failed to save custom agents: {e}"))
}

fn slugify(name: &str) -> String {
    let s: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let trimmed = s.trim_matches('-').to_string();
    if trimmed.is_empty() {
        format!("agent-{}", uuid::Uuid::new_v4().simple())
    } else {
        trimmed.chars().take(48).collect()
    }
}

#[tauri::command]
pub async fn list_agents(state: State<'_, AppState>) -> CmdResult<Vec<AgentProfile>> {
    let mut by_id: HashMap<String, AgentProfile> = HashMap::new();
    let mut order: Vec<String> = Vec::new();

    for ag in builtin_agents() {
        order.push(ag.id.clone());
        by_id.insert(ag.id.clone(), ag);
    }

    for ag in load_local_agents(&state.paths.data_dir) {
        if !by_id.contains_key(&ag.id) {
            order.push(ag.id.clone());
        }
        by_id.insert(ag.id.clone(), ag);
    }

    let coord_url = {
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.mesh.normalized_coordination_server()
    };
    if !coord_url.trim().is_empty() {
        let url = format!("{}/agents", coord_url.trim_end_matches('/'));
        if let Ok(resp) = state
            .http_client
            .get(&url)
            .timeout(std::time::Duration::from_secs(3))
            .send()
            .await
        {
            if let Ok(json) = resp.json::<serde_json::Value>().await {
                if let Some(arr) = json["agents"].as_array() {
                    for item in arr {
                        if let (Some(id), Some(name), Some(area), Some(prompt)) = (
                            item["id"].as_str(),
                            item["name"].as_str(),
                            item["area"].as_str(),
                            item["system_prompt"].as_str(),
                        ) {
                            if !by_id.contains_key(id) {
                                order.push(id.to_string());
                                by_id.insert(
                                    id.to_string(),
                                    AgentProfile {
                                        id: id.to_string(),
                                        name: name.to_string(),
                                        area: area.to_string(),
                                        description: item["description"]
                                            .as_str()
                                            .unwrap_or("Agente publicado en la red")
                                            .to_string(),
                                        system_prompt: prompt.to_string(),
                                        temperature: item["temperature"].as_f64().unwrap_or(0.6)
                                            as f32,
                                        mcp_tools: vec![],
                                        pricing_mode: item["pricing_mode"]
                                            .as_str()
                                            .unwrap_or("free")
                                            .to_string(),
                                        price_karma: item["price_karma"].as_u64().unwrap_or(0),
                                        price_usd: item["price_usd"].as_f64().unwrap_or(0.0) as f32,
                                    },
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(order
        .into_iter()
        .filter_map(|id| by_id.remove(&id))
        .collect())
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn create_and_publish_agent(
    state: State<'_, AppState>,
    name: String,
    area: String,
    description: String,
    system_prompt: String,
    temperature: Option<f32>,
    publish_to_mesh: bool,
    pricing_mode: Option<String>,
    price_karma: Option<u64>,
    price_usd: Option<f32>,
) -> CmdResult<AgentProfile> {
    let clean_name = name.trim().to_string();
    let clean_area = area.trim().to_string();
    let clean_prompt = system_prompt.trim().to_string();
    if clean_name.is_empty() || clean_area.is_empty() || clean_prompt.is_empty() {
        return Err("Nombre, área y system prompt son obligatorios.".into());
    }

    let id = slugify(&clean_name);
    let mode = pricing_mode
        .unwrap_or_else(|| "free".to_string())
        .trim()
        .to_lowercase();
    let profile = AgentProfile {
        id: id.clone(),
        name: clean_name.clone(),
        area: clean_area.clone(),
        description: if description.trim().is_empty() {
            format!("Agente personalizado de {clean_area}")
        } else {
            description.trim().to_string()
        },
        system_prompt: clean_prompt.clone(),
        temperature: temperature.unwrap_or(0.5).clamp(0.0, 2.0),
        mcp_tools: vec![],
        pricing_mode: mode,
        price_karma: price_karma.unwrap_or(0),
        price_usd: price_usd.unwrap_or(0.0).clamp(0.0, 999.0),
    };

    let mut local = load_local_agents(&state.paths.data_dir);
    local.retain(|a| a.id != profile.id);
    local.push(profile.clone());
    save_local_agents(&state.paths.data_dir, &local)?;

    if publish_to_mesh {
        let coord_url = {
            let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
            cfg.mesh.normalized_coordination_server()
        };
        let identity_path = state.paths.data_dir.join("node_identity.key");
        let identity = hivebear_mesh::NodeIdentity::load_or_generate(&identity_path)
            .unwrap_or_else(|_| hivebear_mesh::NodeIdentity::generate());
        let url = format!("{}/agents", coord_url.trim_end_matches('/'));
        let resp = state
            .http_client
            .post(&url)
            .headers(crate::state::relay_sig_headers(&identity, "publish-agent"))
            .json(&serde_json::json!({
                "id": profile.id,
                "name": profile.name,
                "area": profile.area,
                "description": profile.description,
                "system_prompt": profile.system_prompt,
                "temperature": profile.temperature,
                "author_node_id": identity.node_id.to_hex(),
                "updated_ts": 0,
                "pricing_mode": profile.pricing_mode,
                "price_karma": profile.price_karma,
                "price_usd": profile.price_usd,
            }))
            .send()
            .await
            .map_err(|e| format!("Guardado localmente, pero falló publicación en red: {e}"))?;
        if resp.status() == reqwest::StatusCode::FORBIDDEN {
            return Err(
                "Regla de biblioteca: para publicar un agente de pago o Karma, primero debes publicar al menos 1 agente gratuito.".into(),
            );
        }
        if !resp.status().is_success() {
            return Err(format!(
                "Guardado localmente, pero el coordinador rechazó la publicación ({}).",
                resp.status()
            ));
        }
    }

    Ok(profile)
}

#[tauri::command]
pub async fn charge_agent_karma(state: State<'_, AppState>, agent_id: String) -> CmdResult<i64> {
    let coord_url = {
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.mesh.normalized_coordination_server()
    };
    if coord_url.trim().is_empty() {
        return Ok(0);
    }

    let identity_path = state.paths.data_dir.join("node_identity.key");
    let identity = hivebear_mesh::NodeIdentity::load_or_generate(&identity_path)
        .unwrap_or_else(|_| hivebear_mesh::NodeIdentity::generate());
    let url = format!("{}/agents/use", coord_url.trim_end_matches('/'));
    let resp = state
        .http_client
        .post(&url)
        .headers(crate::state::relay_sig_headers(&identity, "use-agent"))
        .json(&serde_json::json!({
            "agent_id": agent_id,
            "buyer_node_id": identity.node_id.to_hex(),
        }))
        .send()
        .await
        .map_err(|e| format!("No se pudo verificar el cobro de Karma del agente: {e}"))?;

    if resp.status() == reqwest::StatusCode::PAYMENT_REQUIRED {
        let msg = resp.text().await.unwrap_or_else(|_| {
            "Saldo de Karma insuficiente para usar este agente. Comparte tu PC para ganar Karma."
                .into()
        });
        return Err(msg);
    }
    if !resp.status().is_success() {
        let msg = resp.text().await.unwrap_or_default();
        return Err(format!("Error al cobrar Karma del agente: {msg}"));
    }

    let body: serde_json::Value = resp.json().await.unwrap_or_default();
    Ok(body["charged_karma"].as_i64().unwrap_or(0))
}
