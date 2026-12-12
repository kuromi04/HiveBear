use crate::error::CmdResult;
use hivebear_core::agents::{builtin_agents, AgentProfile};

#[tauri::command]
pub fn list_agents() -> CmdResult<Vec<AgentProfile>> {
    Ok(builtin_agents())
}
