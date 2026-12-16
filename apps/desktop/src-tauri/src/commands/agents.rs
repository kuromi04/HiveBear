use crate::error::CmdResult;
use crate::state::AppState;
use hivebear_core::agents::{builtin_agents, find_agent, AgentProfile};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use tauri::State;

pub fn load_local_agents(data_dir: &Path) -> Vec<AgentProfile> {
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
        trimmed.chars().take(40).collect()
    }
}

fn load_self_identity(data_dir: &Path) -> hivebear_mesh::NodeIdentity {
    let identity_path = data_dir.join("node_identity.key");
    hivebear_mesh::NodeIdentity::load_or_generate(&identity_path)
        .unwrap_or_else(|_| hivebear_mesh::NodeIdentity::generate())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthorizedAgentTurn {
    pub charged_karma: i64,
    pub system_prompt: String,
    pub temperature: f32,
    pub mcp_tools: Vec<String>,
    pub preferred_model: Option<String>,
}

#[tauri::command]
pub async fn list_agents(state: State<'_, AppState>) -> CmdResult<Vec<AgentProfile>> {
    let self_hex = load_self_identity(&state.paths.data_dir).node_id.to_hex();
    let mut by_id: HashMap<String, AgentProfile> = HashMap::new();
    let mut order: Vec<String> = Vec::new();

    for ag in builtin_agents() {
        order.push(ag.id.clone());
        by_id.insert(ag.id.clone(), ag);
    }

    for mut ag in load_local_agents(&state.paths.data_dir) {
        if ag.author_node_id.is_none() {
            ag.author_node_id = Some(self_hex.clone());
        }
        ag.is_owner = ag.author_node_id.as_deref() == Some(self_hex.as_str());
        ag.is_builtin = false;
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
                        if let (Some(id), Some(name), Some(area)) = (
                            item["id"].as_str(),
                            item["name"].as_str(),
                            item["area"].as_str(),
                        ) {
                            let author = item["author_node_id"].as_str().map(|s| s.to_string());
                            let is_owner = author.as_deref() == Some(self_hex.as_str());
                            let mcp_tools = item["mcp_tools"]
                                .as_array()
                                .map(|list| {
                                    list.iter()
                                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                                        .collect::<Vec<_>>()
                                })
                                .unwrap_or_default();
                            let preferred_model =
                                item["preferred_model"].as_str().map(|s| s.to_string());
                            let prompt = item["system_prompt"].as_str().unwrap_or("");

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
                                        mcp_tools,
                                        pricing_mode: item["pricing_mode"]
                                            .as_str()
                                            .unwrap_or("free")
                                            .to_string(),
                                        price_karma: item["price_karma"].as_u64().unwrap_or(0),
                                        price_usd: item["price_usd"].as_f64().unwrap_or(0.0) as f32,
                                        author_node_id: author,
                                        preferred_model,
                                        is_owner,
                                        is_builtin: false,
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
    id: Option<String>,
    name: String,
    area: String,
    description: String,
    system_prompt: String,
    temperature: Option<f32>,
    publish_to_mesh: bool,
    pricing_mode: Option<String>,
    price_karma: Option<u64>,
    price_usd: Option<f32>,
    mcp_tools: Option<Vec<String>>,
    preferred_model: Option<String>,
) -> CmdResult<AgentProfile> {
    let clean_name = name.trim().to_string();
    let clean_area = area.trim().to_string();
    let clean_prompt = system_prompt.trim().to_string();
    if clean_name.is_empty() || clean_area.is_empty() || clean_prompt.is_empty() {
        return Err("Nombre, área y system prompt son obligatorios.".into());
    }
    if clean_prompt.chars().count() < 40 {
        return Err(
            "El System Prompt debe tener al menos 40 caracteres para garantizar calidad.".into(),
        );
    }

    let identity = load_self_identity(&state.paths.data_dir);
    let self_hex = identity.node_id.to_hex();
    let short_node = &self_hex[..6.min(self_hex.len())];

    let agent_id = match id.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        Some(existing_id) => existing_id,
        None => format!("{}-{}", slugify(&clean_name), short_node),
    };

    if find_agent(&agent_id).is_some() {
        return Err("No puedes sobrescribir un agente integrado del sistema.".into());
    }

    let mode = pricing_mode
        .unwrap_or_else(|| "free".to_string())
        .trim()
        .to_lowercase();
    let clean_pref = preferred_model
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty());

    let profile = AgentProfile {
        id: agent_id.clone(),
        name: clean_name.clone(),
        area: clean_area.clone(),
        description: if description.trim().is_empty() {
            format!("Agente especializado de {clean_area}")
        } else {
            description.trim().to_string()
        },
        system_prompt: clean_prompt.clone(),
        temperature: temperature.unwrap_or(0.5).clamp(0.0, 2.0),
        mcp_tools: mcp_tools.unwrap_or_default(),
        pricing_mode: mode,
        price_karma: price_karma.unwrap_or(0),
        price_usd: price_usd.unwrap_or(0.0).clamp(0.0, 999.0),
        author_node_id: Some(self_hex.clone()),
        preferred_model: clean_pref,
        is_owner: true,
        is_builtin: false,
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
                "author_node_id": self_hex,
                "updated_ts": 0,
                "pricing_mode": profile.pricing_mode,
                "price_karma": profile.price_karma,
                "price_usd": profile.price_usd,
                "mcp_tools": profile.mcp_tools,
                "preferred_model": profile.preferred_model,
            }))
            .send()
            .await
            .map_err(|e| format!("Guardado localmente, pero falló publicación en red: {e}"))?;
        if resp.status() == reqwest::StatusCode::FORBIDDEN {
            return Err(
                "Regla de biblioteca: necesitas ≥10 Karma y al menos 1 agente gratuito activo publicado (o no eres el autor original de este ID)."
                    .into(),
            );
        }
        if !resp.status().is_success() {
            return Err(format!(
                "Guardado localmente, pero el coordinador rechazó la publicación ({}). Revisa que no contenga enlaces spam.",
                resp.status()
            ));
        }
    }

    Ok(profile)
}

#[tauri::command]
pub async fn authorize_agent_use(
    state: State<'_, AppState>,
    agent_id: String,
) -> CmdResult<AuthorizedAgentTurn> {
    if let Some(builtin) = find_agent(&agent_id) {
        return Ok(AuthorizedAgentTurn {
            charged_karma: 0,
            system_prompt: builtin.system_prompt,
            temperature: builtin.temperature,
            mcp_tools: builtin.mcp_tools,
            preferred_model: builtin.preferred_model,
        });
    }

    let self_identity = load_self_identity(&state.paths.data_dir);
    let self_hex = self_identity.node_id.to_hex();

    // Check if owned locally
    let local_match = load_local_agents(&state.paths.data_dir)
        .into_iter()
        .find(|a| a.id == agent_id);
    if let Some(ref loc) = local_match {
        let is_mine = loc
            .author_node_id
            .as_deref()
            .map(|a| a == self_hex)
            .unwrap_or(true);
        if is_mine && !loc.system_prompt.trim().is_empty() {
            return Ok(AuthorizedAgentTurn {
                charged_karma: 0,
                system_prompt: loc.system_prompt.clone(),
                temperature: loc.temperature,
                mcp_tools: loc.mcp_tools.clone(),
                preferred_model: loc.preferred_model.clone(),
            });
        }
    }

    let coord_url = {
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.mesh.normalized_coordination_server()
    };
    if coord_url.trim().is_empty() {
        if let Some(loc) = local_match {
            return Ok(AuthorizedAgentTurn {
                charged_karma: 0,
                system_prompt: loc.system_prompt,
                temperature: loc.temperature,
                mcp_tools: loc.mcp_tools,
                preferred_model: loc.preferred_model,
            });
        }
        return Err("Coordinador no configurado para desbloquear este agente remoto.".into());
    }

    let url = format!("{}/agents/use", coord_url.trim_end_matches('/'));
    let resp = state
        .http_client
        .post(&url)
        .headers(crate::state::relay_sig_headers(&self_identity, "use-agent"))
        .json(&serde_json::json!({
            "agent_id": agent_id,
            "buyer_node_id": self_hex,
        }))
        .send()
        .await
        .map_err(|e| format!("No se pudo verificar el acceso al agente en la red: {e}"))?;

    if resp.status() == reqwest::StatusCode::PAYMENT_REQUIRED {
        let msg = resp.text().await.unwrap_or_else(|_| {
            "Acceso bloqueado: saldo de Karma insuficiente o requiere suscripción PRO.".into()
        });
        return Err(msg);
    }
    if !resp.status().is_success() {
        let msg = resp.text().await.unwrap_or_default();
        return Err(format!("Error al autorizar el agente: {msg}"));
    }

    let body: serde_json::Value = resp.json().await.unwrap_or_default();
    let unlocked_prompt = body["system_prompt"]
        .as_str()
        .map(|s| s.to_string())
        .or_else(|| local_match.as_ref().map(|l| l.system_prompt.clone()))
        .unwrap_or_default();
    let unlocked_temp = body["temperature"]
        .as_f64()
        .map(|v| v as f32)
        .or_else(|| local_match.as_ref().map(|l| l.temperature))
        .unwrap_or(0.6);
    let mcp_tools = body["mcp_tools"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect::<Vec<_>>()
        })
        .or_else(|| local_match.as_ref().map(|l| l.mcp_tools.clone()))
        .unwrap_or_default();
    let preferred_model = body["preferred_model"]
        .as_str()
        .map(|s| s.to_string())
        .or_else(|| local_match.and_then(|l| l.preferred_model));

    Ok(AuthorizedAgentTurn {
        charged_karma: body["charged_karma"].as_i64().unwrap_or(0),
        system_prompt: unlocked_prompt,
        temperature: unlocked_temp,
        mcp_tools,
        preferred_model,
    })
}

#[tauri::command]
pub async fn charge_agent_karma(state: State<'_, AppState>, agent_id: String) -> CmdResult<i64> {
    let res = authorize_agent_use(state, agent_id).await?;
    Ok(res.charged_karma)
}

#[tauri::command]
pub async fn report_agent(state: State<'_, AppState>, agent_id: String) -> CmdResult<usize> {
    let coord_url = {
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.mesh.normalized_coordination_server()
    };
    if coord_url.trim().is_empty() {
        return Err("Coordinador no disponible.".into());
    }
    let identity = load_self_identity(&state.paths.data_dir);
    let url = format!("{}/agents/report", coord_url.trim_end_matches('/'));
    let resp = state
        .http_client
        .post(&url)
        .headers(crate::state::relay_sig_headers(&identity, "report-agent"))
        .json(&serde_json::json!({
            "agent_id": agent_id,
            "reporter_node_id": identity.node_id.to_hex(),
        }))
        .send()
        .await
        .map_err(|e| format!("Error al reportar agente: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("No se pudo reportar el agente ({})", resp.status()));
    }
    let body: serde_json::Value = resp.json().await.unwrap_or_default();
    Ok(body["reports"].as_u64().unwrap_or(1) as usize)
}

#[tauri::command]
pub async fn delete_my_agent(state: State<'_, AppState>, agent_id: String) -> CmdResult<()> {
    if find_agent(&agent_id).is_some() {
        return Err("Los agentes integrados del sistema no se pueden eliminar.".into());
    }
    let mut local = load_local_agents(&state.paths.data_dir);
    local.retain(|a| a.id != agent_id);
    save_local_agents(&state.paths.data_dir, &local)?;

    let coord_url = {
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.mesh.normalized_coordination_server()
    };
    if !coord_url.trim().is_empty() {
        let identity = load_self_identity(&state.paths.data_dir);
        let url = format!("{}/agents/delete", coord_url.trim_end_matches('/'));
        let _ = state
            .http_client
            .post(&url)
            .headers(crate::state::relay_sig_headers(&identity, "delete-agent"))
            .json(&serde_json::json!({
                "agent_id": agent_id,
                "author_node_id": identity.node_id.to_hex(),
            }))
            .send()
            .await;
    }
    Ok(())
}
