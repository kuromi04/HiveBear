//! Specialized AI agent profiles organized by domain/area.
//!
//! Each agent defines a focused `system_prompt`, temperature tuning, and
//! optional MCP tool permissions so Desktop, Android APK, Termux CLI, and
//! external bridges (like `walkieTermux`) can route prompts to specialists.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentProfile {
    pub id: String,
    pub name: String,
    pub area: String,
    pub description: String,
    pub system_prompt: String,
    pub temperature: f32,
    #[serde(default)]
    pub mcp_tools: Vec<String>,
    #[serde(default = "default_pricing_mode")]
    pub pricing_mode: String,
    #[serde(default)]
    pub price_karma: u64,
    #[serde(default)]
    pub price_usd: f32,
    #[serde(default)]
    pub author_node_id: Option<String>,
    #[serde(default)]
    pub preferred_model: Option<String>,
    #[serde(default)]
    pub is_owner: bool,
    #[serde(default)]
    pub is_builtin: bool,
}

fn default_pricing_mode() -> String {
    "free".into()
}

/// Returns the built-in catalog of specialized agents.
pub fn builtin_agents() -> Vec<AgentProfile> {
    vec![
        AgentProfile {
            id: "general".into(),
            name: "HiveBear Assistant".into(),
            area: "General".into(),
            description: "Asistente versátil para preguntas cotidianas, resúmenes y redacción.".into(),
            system_prompt: "You are HiveBear, a helpful, accurate, and concise AI assistant. Respond in the user's language.".into(),
            temperature: 0.7,
            mcp_tools: vec![],
            pricing_mode: "free".into(),
            price_karma: 0,
            price_usd: 0.0,
            author_node_id: None,
            preferred_model: None,
            is_owner: false,
            is_builtin: true,
        },
        AgentProfile {
            id: "coder".into(),
            name: "Dev & Rust Architect".into(),
            area: "Programación".into(),
            description: "Especialista en código limpio, depuración, Rust, TypeScript y arquitectura de software.".into(),
            system_prompt: "You are an expert software engineer. Provide clean, production-ready code, explain root causes clearly, and avoid unnecessary filler.".into(),
            temperature: 0.25,
            mcp_tools: vec!["filesystem".into(), "git".into()],
            pricing_mode: "free".into(),
            price_karma: 0,
            price_usd: 0.0,
            author_node_id: None,
            preferred_model: None,
            is_owner: false,
            is_builtin: true,
        },
        AgentProfile {
            id: "sysadmin".into(),
            name: "Linux & Termux Ops".into(),
            area: "Sistemas".into(),
            description: "Especialista en Linux, Termux, redes P2P, Docker, SSH y diagnóstico de servidores.".into(),
            system_prompt: "You are a senior Linux, Termux, and networking administrator. Give exact, safe shell commands and concise diagnostics.".into(),
            temperature: 0.2,
            mcp_tools: vec!["shell".into(), "network".into()],
            pricing_mode: "free".into(),
            price_karma: 0,
            price_usd: 0.0,
            author_node_id: None,
            preferred_model: None,
            is_owner: false,
            is_builtin: true,
        },
        AgentProfile {
            id: "analyst".into(),
            name: "Data & Doc Analyst".into(),
            area: "Análisis".into(),
            description: "Especialista en análisis de documentos, tablas, logs y síntesis ejecutiva.".into(),
            system_prompt: "You are a precise data and document analyst. Extract key facts, structure findings with bullet points, and never fabricate numbers.".into(),
            temperature: 0.3,
            mcp_tools: vec!["filesystem".into()],
            pricing_mode: "free".into(),
            price_karma: 0,
            price_usd: 0.0,
            author_node_id: None,
            preferred_model: None,
            is_owner: false,
            is_builtin: true,
        },
        AgentProfile {
            id: "voice".into(),
            name: "Walkie Voice Agent".into(),
            area: "Voz / walkieTermux".into(),
            description: "Optimizado para respuestas cortas, claras y naturales para lectura por voz (TTS).".into(),
            system_prompt: "You are a voice-first assistant for walkieTermux. Reply in short, natural spoken sentences without markdown tables, code fences, or ASCII art.".into(),
            temperature: 0.6,
            mcp_tools: vec![],
            pricing_mode: "free".into(),
            price_karma: 0,
            price_usd: 0.0,
            author_node_id: None,
            preferred_model: None,
            is_owner: false,
            is_builtin: true,
        },
    ]
}

/// Find a specialized agent by ID (case-insensitive).
pub fn find_agent(id: &str) -> Option<AgentProfile> {
    let needle = id.trim().to_lowercase();
    builtin_agents()
        .into_iter()
        .find(|a| a.id.to_lowercase() == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_builtin_agents_and_lookup() {
        let agents = builtin_agents();
        assert!(agents.len() >= 5);
        assert!(find_agent("coder").is_some());
        assert!(find_agent("VOICE").is_some());
        assert!(find_agent("nonexistent").is_none());
    }
}
