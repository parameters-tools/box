use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::app::FeedEntry;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionData {
    pub id: String,
    pub title: String,
    pub workspace: PathBuf,
    pub updated_at: u64,
    pub messages: Vec<Value>,
    pub feed: Vec<FeedEntry>,
}

pub fn sessions_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".local/share/box/sessions")
}

pub fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn new_session_id() -> String {
    let secs = now_epoch_secs();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_millis())
        .unwrap_or(0);
    format!("box-{secs}-{nanos:03}")
}

pub fn validate_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn save_session(session: &SessionData) {
    if session.messages.is_empty() && session.feed.len() <= 1 {
        return;
    }
    if !validate_session_id(&session.id) {
        return;
    }
    let dir = sessions_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    let path = dir.join(format!("{}.json", session.id));
    if let Ok(json) = serde_json::to_vec(session) {
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&path)
            {
                let _ = file.write_all(&json);
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
            }
        }
        #[cfg(not(unix))]
        {
            let _ = std::fs::write(path, json);
        }
    }
}

pub fn list_sessions() -> Vec<SessionData> {
    let dir = sessions_dir();
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut sessions = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(data) = serde_json::from_str::<SessionData>(&raw) {
                sessions.push(data);
            }
        }
    }
    sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    sessions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_unique_session_ids() {
        let id1 = new_session_id();
        assert!(id1.starts_with("box-"));
        assert!(validate_session_id(&id1));
    }

    #[test]
    fn rejects_path_traversal_session_ids() {
        assert!(!validate_session_id(""));
        assert!(!validate_session_id("../../evil"));
        assert!(!validate_session_id("foo/bar"));
        assert!(!validate_session_id("a b"));
        assert!(validate_session_id("box-123_abc"));
    }
}
