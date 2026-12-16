//! Walkie Mode helpers for `walkieTermux` voice-first radio & TTS integration.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// Strip markdown, code fences, URLs, and symbols that sound unnatural in TTS.
pub fn sanitize_for_tts(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_code_block = false;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_code_block = !in_code_block;
            continue;
        }
        if in_code_block {
            continue;
        }
        if trimmed.starts_with('|') && trimmed.ends_with('|') {
            continue;
        }
        let cleaned = trimmed
            .trim_start_matches('#')
            .trim_start_matches('>')
            .trim_start_matches("- ")
            .trim_start_matches("* ")
            .replace("**", "")
            .replace("__", "")
            .replace('`', "");
        if !cleaned.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&cleaned);
        }
    }

    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Incremental sentence splitter for low-latency TTS playback (<1s first audio).
#[derive(Default)]
pub struct WalkieSentenceBuffer {
    buf: String,
}

impl WalkieSentenceBuffer {
    pub fn push(&mut self, token: &str) -> Vec<String> {
        self.buf.push_str(token);
        let mut ready = Vec::new();
        while let Some(idx) = self.find_sentence_end() {
            let chunk: String = self.buf.drain(..=idx).collect();
            let clean = sanitize_for_tts(&chunk);
            if !clean.is_empty() {
                ready.push(clean);
            }
        }
        ready
    }

    pub fn flush(&mut self) -> Option<String> {
        let rest = std::mem::take(&mut self.buf);
        let clean = sanitize_for_tts(&rest);
        if clean.is_empty() {
            None
        } else {
            Some(clean)
        }
    }

    fn find_sentence_end(&self) -> Option<usize> {
        for (i, ch) in self.buf.char_indices() {
            if matches!(ch, '.' | '!' | '?' | '\n') && i >= 16 {
                return Some(i);
            }
        }
        None
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WalkieTurn {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WalkieSession {
    pub session_id: String,
    pub agent_id: String,
    pub turns: Vec<WalkieTurn>,
}

impl WalkieSession {
    pub fn load(data_dir: &Path, session_id: &str, agent_id: &str) -> Self {
        let safe_id: String = session_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let path = data_dir
            .join("walkie_sessions")
            .join(format!("{safe_id}.json"));
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(mut s) = serde_json::from_str::<WalkieSession>(&raw) {
                s.agent_id = agent_id.to_string();
                return s;
            }
        }
        Self {
            session_id: safe_id,
            agent_id: agent_id.to_string(),
            turns: Vec::new(),
        }
    }

    pub fn save(&self, data_dir: &Path) {
        let dir = data_dir.join("walkie_sessions");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("{}.json", self.session_id));
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sanitize_and_sentence_buffer() {
        let mut buf = WalkieSentenceBuffer::default();
        let s1 = buf.push("Hola **amigo**, este es un mensaje largo de prueba. ");
        assert_eq!(s1.len(), 1);
        assert_eq!(s1[0], "Hola amigo, este es un mensaje largo de prueba.");
        let s2 = buf.push("¿Cómo estás?");
        assert!(s2.is_empty());
        assert_eq!(buf.flush().as_deref(), Some("¿Cómo estás?"));
    }
}
