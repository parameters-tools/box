use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderPreset {
    SarvamAi,
    OpenAi,
    Groq,
    OpenRouter,
    Ollama,
    Custom,
}

pub const ALL_PRESETS: &[ProviderPreset] = &[
    ProviderPreset::SarvamAi,
    ProviderPreset::OpenAi,
    ProviderPreset::Groq,
    ProviderPreset::OpenRouter,
    ProviderPreset::Ollama,
    ProviderPreset::Custom,
];

impl ProviderPreset {
    pub fn id(self) -> &'static str {
        match self {
            ProviderPreset::SarvamAi => "sarvam-ai",
            ProviderPreset::OpenAi => "openai",
            ProviderPreset::Groq => "groq",
            ProviderPreset::OpenRouter => "openrouter",
            ProviderPreset::Ollama => "ollama",
            ProviderPreset::Custom => "custom",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            ProviderPreset::SarvamAi => "Sarvam AI",
            ProviderPreset::OpenAi => "OpenAI",
            ProviderPreset::Groq => "Groq",
            ProviderPreset::OpenRouter => "OpenRouter",
            ProviderPreset::Ollama => "Ollama (Local)",
            ProviderPreset::Custom => "Custom OpenAI-Compatible",
        }
    }

    pub fn default_base_url(self) -> &'static str {
        match self {
            ProviderPreset::SarvamAi => "https://api.sarvam.ai/v2/chat/completions",
            ProviderPreset::OpenAi => "https://api.openai.com/v1/chat/completions",
            ProviderPreset::Groq => "https://api.groq.com/openai/v1/chat/completions",
            ProviderPreset::OpenRouter => "https://openrouter.ai/api/v1/chat/completions",
            ProviderPreset::Ollama => "http://127.0.0.1:11434",
            ProviderPreset::Custom => "https://api.openai.com/v1/chat/completions",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            ProviderPreset::SarvamAi => "deepseekv4.1-flash-1017",
            ProviderPreset::OpenAi => "gpt-4o-mini",
            ProviderPreset::Groq => "llama-3.3-70b-versatile",
            ProviderPreset::OpenRouter => "openai/gpt-4o-mini",
            ProviderPreset::Ollama => "gemma4:31b-cloud",
            ProviderPreset::Custom => "gpt-4o-mini",
        }
    }

    pub fn needs_key(self) -> bool {
        self != ProviderPreset::Ollama
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedConfig {
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
}

pub fn config_path() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".config/box/config.json")
}

pub fn load_saved_config() -> Option<SavedConfig> {
    let path = config_path();
    let meta = std::fs::metadata(&path).ok()?;
    if meta.len() > 64 * 1024 {
        return None;
    }
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn validate_base_url(url: &str, has_api_key: bool) -> Result<(), String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("Base URL cannot be empty.".to_string());
    }
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return Err(
            "Base URL must not contain whitespace, control characters, or backslashes."
                .to_string(),
        );
    }
    if trimmed.starts_with("https://") {
        return Ok(());
    }
    if let Some(rest) = trimmed.strip_prefix("http://") {
        if !has_api_key {
            return Ok(());
        }
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.contains('@') {
            return Err(
                "Refusing to send an API key over http:// URL containing userinfo ('@')."
                    .to_string(),
            );
        }
        let (host, port_opt) = if let Some(after_open) = authority.strip_prefix('[') {
            let Some((ipv6, tail)) = after_open.split_once(']') else {
                return Err("Invalid IPv6 host in base URL.".to_string());
            };
            let port = if tail.is_empty() {
                None
            } else if let Some(p) = tail.strip_prefix(':') {
                Some(p)
            } else {
                return Err(
                    "Refusing to send an API key over plaintext http:// to a non-localhost endpoint. Use https://."
                        .to_string(),
                );
            };
            (format!("[{ipv6}]"), port)
        } else if let Some((h, p)) = authority.split_once(':') {
            (h.to_ascii_lowercase(), Some(p))
        } else {
            (authority.to_ascii_lowercase(), None)
        };
        let valid_port = port_opt.is_none_or(|p| {
            !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) && p.parse::<u16>().is_ok()
        });
        let is_loopback =
            valid_port && matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]");
        if is_loopback {
            return Ok(());
        }
        return Err(
            "Refusing to send an API key over plaintext http:// to a non-localhost endpoint. Use https://."
                .to_string(),
        );
    }
    Err("Base URL must start with https:// or http://.".to_string())
}

pub fn save_config(cfg: &SavedConfig) -> Result<PathBuf, String> {
    let has_key = cfg
        .api_key
        .as_deref()
        .is_some_and(|k| !k.trim().is_empty());
    validate_base_url(&cfg.base_url, has_key)?;

    let path = config_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Create config dir failed: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    let json = serde_json::to_string_pretty(cfg)
        .map_err(|e| format!("Serialize config failed: {e}"))?;

    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| format!("Open config failed: {e}"))?;
        file.write_all(json.as_bytes())
            .map_err(|e| format!("Write config failed: {e}"))?;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&path, json).map_err(|e| format!("Write config failed: {e}"))?;
    }

    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_have_valid_defaults() {
        for p in ALL_PRESETS {
            assert!(!p.default_base_url().is_empty());
            assert!(!p.default_model().is_empty());
        }
        assert!(!ProviderPreset::Ollama.needs_key());
        assert!(ProviderPreset::SarvamAi.needs_key());
    }

    #[test]
    fn validates_base_url_for_api_keys() {
        assert!(validate_base_url("https://api.openai.com/v1/chat/completions", true).is_ok());
        assert!(validate_base_url("http://127.0.0.1:11434", true).is_ok());
        assert!(validate_base_url("http://localhost:8000/v1", true).is_ok());
        assert!(validate_base_url("http://[::1]:8000/v1", true).is_ok());
        assert!(validate_base_url("http://remote.example.com/v1", false).is_ok());
        assert!(validate_base_url("http://remote.example.com/v1", true).is_err());
        assert!(validate_base_url("http://localhost@evil.com/v1", true).is_err());
        assert!(validate_base_url("http://[::1]@evil.com/v1", true).is_err());
        assert!(validate_base_url("http://[::1].evil.com/v1", true).is_err());
        assert!(validate_base_url("http://127.0.0.1\\evil.com/v1", true).is_err());
        assert!(validate_base_url("http://localhost:99999/v1", true).is_err());
        assert!(validate_base_url("http://localhost:8000\nX-Inject: 1", true).is_err());
        assert!(validate_base_url("ftp://example.com", false).is_err());
    }
}
