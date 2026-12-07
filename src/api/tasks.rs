use std::sync::Arc;

use crate::crypto::hex_encode;
use crate::models::TaskStatus;
use crate::AppState;

fn random_id() -> String {
    let mut bytes = [0u8; 8];
    if getrandom::fill(&mut bytes).is_err() {
        return format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
    }
    hex_encode(&bytes)
}

/// 创建一个 pending 状态的任务并返回 id。
pub fn create(state: &AppState, kind: &str) -> String {
    let id = random_id();
    let task = TaskStatus {
        id: id.clone(),
        kind: kind.to_string(),
        status: "pending".to_string(),
        ..Default::default()
    };
    state.tasks.lock().unwrap().insert(id.clone(), task);
    id
}

pub fn update(state: &AppState, id: &str, f: impl FnOnce(&mut TaskStatus)) {
    if let Some(task) = state.tasks.lock().unwrap().get_mut(id) {
        f(task);
    }
}

pub fn get(state: &AppState, id: &str) -> Option<TaskStatus> {
    state.tasks.lock().unwrap().get(id).cloned()
}

pub fn list(state: &AppState) -> Vec<TaskStatus> {
    state.tasks.lock().unwrap().values().cloned().collect()
}

pub type SharedState = Arc<AppState>;
