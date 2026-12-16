use crate::error::CmdResult;
use crate::state::AppState;
use hivebear_inference::types::{ChatMessage, ModelInfo};
use hivebear_persistence::MessageRole;
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{Emitter, State};

#[derive(Serialize)]
pub struct LoadedModel {
    pub handle_id: u64,
    pub model_path: String,
    pub engine: String,
}

#[derive(Clone, Serialize)]
pub struct ChatStreamEvent {
    pub stream_id: String,
    pub conversation_id: Option<String>,
    /// "token" | "status" | "error" | "done"
    pub kind: &'static str,
    pub text: String,
}

fn emit_stream_event(
    window: &tauri::WebviewWindow,
    stream_id: &str,
    conversation_id: &Option<String>,
    kind: &'static str,
    text: impl Into<String>,
) {
    let payload = ChatStreamEvent {
        stream_id: stream_id.to_string(),
        conversation_id: conversation_id.clone(),
        kind,
        text: text.into(),
    };
    let _ = window.emit("chat-stream-event", &payload);
}

struct StreamCancelGuard<'a> {
    state: &'a AppState,
    stream_id: String,
}

impl Drop for StreamCancelGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut map) = self.state.active_streams.lock() {
            map.remove(&self.stream_id);
        }
    }
}

#[tauri::command]
pub fn cancel_stream_chat(state: State<'_, AppState>, stream_id: Option<String>) -> CmdResult<()> {
    let map = state
        .active_streams
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(id) = stream_id {
        if let Some(flag) = map.get(&id) {
            flag.store(true, Ordering::Relaxed);
        }
    } else {
        for flag in map.values() {
            flag.store(true, Ordering::Relaxed);
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn load_model(
    state: State<'_, AppState>,
    model_path: String,
    context_length: Option<u32>,
    gpu_layers: Option<u32>,
) -> CmdResult<LoadedModel> {
    let mut load_config = hivebear_inference::LoadConfig::default();
    if let Some(ctx) = context_length {
        load_config.context_length = ctx;
    }
    if let Some(layers) = gpu_layers {
        load_config.offload.gpu_layers = Some(layers);
        load_config.offload.auto = false;
    }

    let resolved = state
        .registry
        .resolve(&model_path)
        .await
        .map_err(|e| format!("Failed to resolve model '{}': {e}", model_path))?;

    let _ = state
        .registry
        .ensure_tokenizer(&model_path, &resolved)
        .await;

    let handle = state
        .orchestrator
        .load(&resolved, &load_config)
        .await
        .map_err(|e| String::from(crate::error::CommandError::from(e)))?;

    Ok(LoadedModel {
        handle_id: handle.id,
        model_path: handle.model_path.display().to_string(),
        engine: format!("{:?}", handle.engine),
    })
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn stream_chat(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
    handle_id: u64,
    messages: Vec<ChatMessage>,
    temperature: Option<f32>,
    max_tokens: Option<u32>,
    stream_id: Option<String>,
    conversation_id: Option<String>,
) -> CmdResult<String> {
    use futures::StreamExt;

    let sid = stream_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let cancel_flag = Arc::new(AtomicBool::new(false));
    {
        let mut active = state
            .active_streams
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        active.insert(sid.clone(), Arc::clone(&cancel_flag));
    }
    let _guard = StreamCancelGuard {
        state: &state,
        stream_id: sid.clone(),
    };

    let models = state.orchestrator.loaded_models();
    let is_local_loaded = models.iter().any(|m| m.handle_id == handle_id);

    let mesh_session = {
        let sessions = state
            .mesh_peer_connections
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        sessions.get(&handle_id).cloned().or_else(|| {
            if !is_local_loaded && (sessions.len() == 1 || handle_id >= 100_000) {
                sessions.values().next().cloned()
            } else {
                None
            }
        })
    };

    let result = if let Some(session) = mesh_session {
        stream_mesh_peer_chat(
            &state,
            &window,
            &session,
            messages,
            temperature,
            max_tokens,
            &sid,
            &conversation_id,
            &cancel_flag,
        )
        .await
    } else {
        let info = models
            .iter()
            .find(|m| m.handle_id == handle_id)
            .ok_or_else(|| String::from("Model not loaded"))?;

        let handle = hivebear_inference::ModelHandle {
            id: handle_id,
            model_path: info.model_path.clone().into(),
            engine: info.engine,
        };

        // Load enabled MCP servers and their tools (if any)
        let mcp_servers: Vec<_> = hivebear_core::mcp::load_mcp_servers(&state.paths.data_dir)
            .into_iter()
            .filter(|s| s.enabled)
            .collect();
        let mut mcp_tools = Vec::new();
        for srv in &mcp_servers {
            if let Ok(tools) = hivebear_inference::mcp::list_server_tools(srv).await {
                mcp_tools.extend(tools);
            }
        }

        let mut working_messages = messages;
        if !mcp_tools.is_empty() {
            let tool_list_desc: Vec<String> = mcp_tools
                .iter()
                .map(|t| format!("- {}: {}", t.name, t.description))
                .collect();
            let mcp_instruction = format!(
                "You have access to MCP tools:\n{}\nIf you need to call a tool, respond ONLY with JSON: {{\"tool\": \"<name>\", \"arguments\": {{...}}}}.",
                tool_list_desc.join("\n")
            );
            working_messages.insert(0, ChatMessage::System(mcp_instruction));
        }

        let mut full_text = String::new();
        let mut stream_error: Option<String> = None;

        for _round in 0..2 {
            full_text.clear();
            let mut request = hivebear_inference::GenerateRequest {
                messages: working_messages.clone(),
                model_name: Some(info.model_path.clone()),
                ..Default::default()
            };
            if let Some(t) = temperature {
                request.sampling.temperature = t;
            }
            if let Some(m) = max_tokens {
                request.max_tokens = m;
            }

            let mut stream = state
                .orchestrator
                .stream(&handle, &request)
                .map_err(|e| String::from(crate::error::CommandError::from(e)))?;

            while let Some(item) = stream.next().await {
                if cancel_flag.load(Ordering::Relaxed) {
                    break;
                }
                match item {
                    Ok(token) => {
                        full_text.push_str(&token.text);
                        emit_stream_event(&window, &sid, &conversation_id, "token", &token.text);
                    }
                    Err(e) => {
                        let message = e.to_string();
                        emit_stream_event(&window, &sid, &conversation_id, "error", &message);
                        stream_error = Some(message);
                        break;
                    }
                }
            }

            if cancel_flag.load(Ordering::Relaxed) || stream_error.is_some() || mcp_tools.is_empty()
            {
                break;
            }

            if let Some(tc) = hivebear_inference::tool_calling::parse_tool_call(&full_text) {
                if let Some(tool_meta) = mcp_tools.iter().find(|t| t.name == tc.tool_name) {
                    if let Some(srv) = mcp_servers.iter().find(|s| s.id == tool_meta.server_id) {
                        emit_stream_event(
                            &window,
                            &sid,
                            &conversation_id,
                            "status",
                            format!("Ejecutando herramienta MCP: {}…", tc.tool_name),
                        );
                        let tool_out = match hivebear_inference::mcp::call_server_tool(
                            srv,
                            &tc.tool_name,
                            tc.arguments.clone(),
                        )
                        .await
                        {
                            Ok(out) => out,
                            Err(err) => format!("MCP tool error: {err}"),
                        };
                        working_messages.push(ChatMessage::Assistant(full_text.clone()));
                        working_messages.push(ChatMessage::ToolResult {
                            tool_call_id: tc.call_id,
                            content: tool_out,
                        });
                        continue;
                    }
                }
            }
            break;
        }

        emit_stream_event(&window, &sid, &conversation_id, "done", "");

        if full_text.trim().is_empty() && !cancel_flag.load(Ordering::Relaxed) {
            Err(match stream_error {
                Some(message) => message,
                None => format!(
                    "The model produced no output (engine: {:?}). Unload and load the model again, \
                     or install a different model.",
                    info.engine
                ),
            })
        } else {
            if let Some(message) = stream_error {
                tracing::warn!("chat stream ended early for handle {handle_id}: {message}");
            }
            Ok(full_text)
        }
    };

    // Persist assistant response directly to its originating conversation in SQLite,
    // so background / tab-switched / minimized APK generations always save to the
    // right conversation and never leak into a newly opened chat.
    if let (Ok(ref reply), Some(ref conv_id)) = (&result, &conversation_id) {
        if !reply.trim().is_empty() {
            let _ = state
                .chat_db
                .add_message(conv_id, MessageRole::Assistant, reply, None);
        }
    }

    result
}

#[allow(clippy::too_many_arguments)]
async fn stream_mesh_relay_chat(
    state: &AppState,
    window: &tauri::WebviewWindow,
    worker_node_id: &str,
    model_name: &str,
    messages: Vec<ChatMessage>,
    temperature: Option<f32>,
    max_tokens: Option<u32>,
    stream_id: &str,
    conversation_id: &Option<String>,
    cancel_flag: &AtomicBool,
) -> CmdResult<String> {
    let coord_url = {
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.mesh.normalized_coordination_server()
    };
    let base = coord_url.trim_end_matches('/').to_string();

    let identity_path = state.paths.data_dir.join("node_identity.key");
    let identity = hivebear_mesh::NodeIdentity::load_or_generate(&identity_path)
        .unwrap_or_else(|_| hivebear_mesh::NodeIdentity::generate());
    let client_id = identity.node_id.to_hex();

    let messages_json =
        serde_json::to_string(&messages).map_err(|e| format!("Serialization error: {e}"))?;

    let enqueue_resp = state
        .http_client
        .post(format!("{base}/relay/request"))
        .headers(crate::state::relay_sig_headers(&identity, "relay-request"))
        .json(&serde_json::json!({
            "worker_node_id": worker_node_id,
            "client_node_id": client_id,
            "model_id": model_name,
            "messages_json": messages_json,
            "max_tokens": max_tokens.unwrap_or(1024).min(2048),
            "temperature": temperature.unwrap_or(0.7),
        }))
        .send()
        .await
        .map_err(|e| format!("Relay HTTPS unreachable: {e}"))?;

    if !enqueue_resp.status().is_success() {
        let txt = enqueue_resp.text().await.unwrap_or_default();
        return Err(format!("Relay rejected request: {txt}"));
    }
    let enqueue_json: serde_json::Value = enqueue_resp
        .json()
        .await
        .map_err(|e| format!("Invalid relay response: {e}"))?;
    let req_id = enqueue_json["request_id"]
        .as_str()
        .ok_or_else(|| "Missing request_id from relay".to_string())?
        .to_string();

    emit_stream_event(
        window,
        stream_id,
        conversation_id,
        "status",
        "Conectado por Relay HTTPS global…",
    );
    let mut emitted_len = 0usize;
    let mut full_text = String::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(180);

    while tokio::time::Instant::now() < deadline {
        if cancel_flag.load(Ordering::Relaxed) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(450)).await;
        if cancel_flag.load(Ordering::Relaxed) {
            break;
        }
        let res_resp = match state
            .http_client
            .get(format!("{base}/relay/result?request_id={req_id}"))
            .headers(crate::state::relay_sig_headers(&identity, "relay-result"))
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r,
            Ok(r) if r.status().as_u16() == 401 || r.status().as_u16() == 403 => {
                emit_stream_event(window, stream_id, conversation_id, "done", "");
                return Err(
                    "El relay rechazó la firma de este dispositivo (reloj desincronizado?)".into(),
                );
            }
            _ => continue,
        };
        let Ok(data) = res_resp.json::<serde_json::Value>().await else {
            continue;
        };
        if let Some(txt) = data["text"].as_str() {
            if txt.len() > emitted_len {
                let delta = &txt[emitted_len..];
                if emitted_len == 0 {
                    emit_stream_event(window, stream_id, conversation_id, "status", "");
                }
                emit_stream_event(window, stream_id, conversation_id, "token", delta);
                emitted_len = txt.len();
                full_text = txt.to_string();
            }
        }
        if let Some(err) = data["error"].as_str() {
            if !err.is_empty() {
                emit_stream_event(window, stream_id, conversation_id, "error", err);
                emit_stream_event(window, stream_id, conversation_id, "done", "");
                return Err(err.to_string());
            }
        }
        if data["is_done"].as_bool().unwrap_or(false) {
            break;
        }
    }

    emit_stream_event(window, stream_id, conversation_id, "done", "");
    if full_text.trim().is_empty() && !cancel_flag.load(Ordering::Relaxed) {
        return Err("Tiempo de espera agotado esperando respuesta por Relay HTTPS.".into());
    }

    let approx_tokens = (full_text.split_whitespace().count() as u64).max(1);
    if !full_text.trim().is_empty() && client_id != worker_node_id {
        let receipt = hivebear_mesh::karma::WorkReceipt::sign(
            &identity,
            worker_node_id.to_string(),
            approx_tokens,
            false,
        );
        tauri::async_runtime::spawn(async move {
            let client = hivebear_mesh::discovery::server::CoordinationServerClient::new(coord_url);
            let _ = client.claim_karma_receipt(&receipt).await;
        });
    }

    Ok(full_text)
}

#[tauri::command]
pub async fn unload_model(state: State<'_, AppState>, handle_id: u64) -> CmdResult<()> {
    {
        let mut mesh_sessions = state
            .mesh_peer_connections
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if mesh_sessions.remove(&handle_id).is_some() {
            return Ok(());
        }
        if (handle_id >= 100_000 || handle_id >= (1u64 << 50)) && !mesh_sessions.is_empty() {
            mesh_sessions.clear();
            return Ok(());
        }
    }
    let models = state.orchestrator.loaded_models();
    let info = models
        .iter()
        .find(|m| m.handle_id == handle_id)
        .ok_or_else(|| String::from("Model not loaded"))?;

    let handle = hivebear_inference::ModelHandle {
        id: handle_id,
        model_path: info.model_path.clone().into(),
        engine: info.engine,
    };

    state
        .orchestrator
        .unload(&handle)
        .await
        .map_err(|e| String::from(crate::error::CommandError::from(e)))
}

#[tauri::command]
pub fn list_loaded_models(state: State<'_, AppState>) -> CmdResult<Vec<ModelInfo>> {
    let mut list = state.orchestrator.loaded_models();
    let mesh_sessions = state
        .mesh_peer_connections
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    for session in mesh_sessions.values() {
        list.push(ModelInfo {
            handle_id: session.handle_id,
            model_path: format!("Mesh: {} ({})", session.model_name, session.peer_addr),
            engine: hivebear_core::types::InferenceEngine::Mesh,
            context_length: 4096,
            gpu_layers: None,
        });
    }
    Ok(list)
}

#[allow(clippy::too_many_arguments)]
async fn stream_mesh_peer_chat(
    state: &AppState,
    window: &tauri::WebviewWindow,
    session: &crate::state::MeshPeerSession,
    messages: Vec<ChatMessage>,
    temperature: Option<f32>,
    max_tokens: Option<u32>,
    stream_id: &str,
    conversation_id: &Option<String>,
    cancel_flag: &AtomicBool,
) -> CmdResult<String> {
    if session.use_relay {
        if let Some(ref worker_id) = session.worker_node_id {
            return stream_mesh_relay_chat(
                state,
                window,
                worker_id,
                &session.model_name,
                messages,
                temperature,
                max_tokens,
                stream_id,
                conversation_id,
                cancel_flag,
            )
            .await;
        }
    }

    let identity_path = state.paths.data_dir.join("node_identity.key");
    let identity = hivebear_mesh::NodeIdentity::load_or_generate(&identity_path)
        .unwrap_or_else(|_| hivebear_mesh::NodeIdentity::generate());
    let security_mode = hivebear_mesh::MeshSecurityMode::default();
    let transport: Arc<dyn hivebear_mesh::transport::MeshTransport> =
        Arc::new(hivebear_mesh::transport::quic::QuicTransport::new(
            identity.node_id.clone(),
            security_mode,
            None,
        ));

    let peer_id = transport.connect(session.peer_addr).await.map_err(|e| {
        format!(
            "Failed to connect to mesh peer at {}: {e}",
            session.peer_addr
        )
    })?;

    let session_id = uuid::Uuid::new_v4();
    let messages_json =
        serde_json::to_string(&messages).map_err(|e| format!("Serialization error: {e}"))?;

    let req_msg = hivebear_mesh::transport::protocol::MeshMessage::InferenceRequest {
        session_id,
        model_id: session.model_name.clone(),
        messages_json,
        max_tokens: max_tokens.unwrap_or(1024).min(2048),
        temperature: temperature.unwrap_or(0.7),
        top_p: 0.9,
    };

    transport
        .send(&peer_id, req_msg)
        .await
        .map_err(|e| format!("Failed to send inference request to peer: {e}"))?;

    let mut full_text = String::new();
    let mut tokens_received: u64 = 0;
    let mut stream_error: Option<String> = None;
    let mut saw_keepalive = false;

    loop {
        if cancel_flag.load(Ordering::Relaxed) {
            let _ = transport
                .send(
                    &peer_id,
                    hivebear_mesh::transport::protocol::MeshMessage::ReleaseSession { session_id },
                )
                .await;
            break;
        }
        let wait_secs = if saw_keepalive {
            45
        } else if tokens_received == 0 {
            300
        } else {
            120
        };
        let recv_fut =
            tokio::time::timeout(std::time::Duration::from_millis(750), transport.recv());
        let elapsed_limit = wait_secs;
        let _ = elapsed_limit;
        // Poll in short slices so user cancellation reacts within <750ms instead of 45-300s
        let mut waited_ms = 0u64;
        let max_wait_ms = wait_secs * 1000;
        let msg_res = loop {
            if cancel_flag.load(Ordering::Relaxed) {
                break None;
            }
            match tokio::time::timeout(std::time::Duration::from_millis(750), transport.recv())
                .await
            {
                Ok(res) => break Some(res),
                Err(_) => {
                    waited_ms += 750;
                    if waited_ms >= max_wait_ms {
                        break Some(Err(hivebear_mesh::MeshError::Transport(
                            "Tiempo de espera agotado esperando respuesta del nodo PC remoto."
                                .into(),
                        )));
                    }
                }
            }
        };
        drop(recv_fut);

        let Some(inner) = msg_res else {
            let _ = transport
                .send(
                    &peer_id,
                    hivebear_mesh::transport::protocol::MeshMessage::ReleaseSession { session_id },
                )
                .await;
            break;
        };

        match inner {
            Ok((
                _from,
                hivebear_mesh::transport::protocol::MeshMessage::InferenceToken {
                    text,
                    is_done,
                    ..
                },
            )) => {
                if is_done {
                    break;
                }
                if text.is_empty() {
                    saw_keepalive = true;
                    emit_stream_event(
                        window,
                        stream_id,
                        conversation_id,
                        "status",
                        "PC cargando el modelo…",
                    );
                    continue;
                }
                if tokens_received == 0 {
                    emit_stream_event(window, stream_id, conversation_id, "status", "");
                }
                tokens_received = tokens_received.saturating_add(1);
                full_text.push_str(&text);
                emit_stream_event(window, stream_id, conversation_id, "token", &text);
            }
            Ok((
                _from,
                hivebear_mesh::transport::protocol::MeshMessage::InferenceComplete {
                    error, ..
                },
            )) => {
                if let Some(err) = error {
                    emit_stream_event(window, stream_id, conversation_id, "error", &err);
                    stream_error = Some(err);
                }
                break;
            }
            Ok((_from, hivebear_mesh::transport::protocol::MeshMessage::Error { message, .. })) => {
                emit_stream_event(window, stream_id, conversation_id, "error", &message);
                stream_error = Some(message);
                break;
            }
            Err(e) => {
                let err_str = e.to_string();
                emit_stream_event(window, stream_id, conversation_id, "error", &err_str);
                stream_error = Some(err_str);
                break;
            }
            _ => {}
        }
    }

    let _ = transport.disconnect(&peer_id).await;
    emit_stream_event(window, stream_id, conversation_id, "done", "");

    if tokens_received > 0 && identity.node_id != peer_id {
        let coord_url = {
            let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
            cfg.mesh.coordination_server.clone()
        };
        if !coord_url.trim().is_empty() {
            let is_lan = hivebear_mesh::karma::is_lan_addr(session.peer_addr);
            let receipt = hivebear_mesh::karma::WorkReceipt::sign(
                &identity,
                peer_id.to_hex(),
                tokens_received,
                is_lan,
            );
            tauri::async_runtime::spawn(async move {
                let client =
                    hivebear_mesh::discovery::server::CoordinationServerClient::new(coord_url);
                if let Err(e) = client.claim_karma_receipt(&receipt).await {
                    tracing::debug!("Background Karma receipt submission skipped: {e}");
                }
            });
        }
    }

    if full_text.trim().is_empty() && !cancel_flag.load(Ordering::Relaxed) {
        return Err(match stream_error {
            Some(err) => err,
            None => format!(
                "The remote mesh peer ({}) returned no output. Verify that the model is loaded on the peer.",
                session.peer_addr
            ),
        });
    }

    Ok(full_text)
}
