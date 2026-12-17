use crate::managers::{audio::AudioRecordingManager, subscription_cli::pool::{self, Owner, Trigger}};
use crate::settings::{AstraCodexProcessMode, CliKind};
use serde::Serialize;
use specta::Type;
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Clone, Copy, PartialEq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ActivityState { Starting, Ready, Busy, Releasing, Idle, Stopping }

#[derive(Clone, PartialEq, Serialize, Type)]
pub(crate) struct Retention {
    pub owner: Owner,
    pub mode: AstraCodexProcessMode,
    pub minutes: Option<u32>,
    pub deadline_ms: Option<i64>,
}

#[derive(Clone, PartialEq, Serialize, Type)]
pub(crate) struct Activity {
    pub id: String,
    pub kind: Option<CliKind>,
    pub state: ActivityState,
    pub trigger: Trigger,
    pub started_ms: i64,
    pub started_by: Option<Owner>,
    pub profile: Option<String>,
    pub active_owner: Option<Owner>,
    pub policies: Vec<Retention>,
    pub pid: Option<u32>,
    pub ram_bytes: Option<u64>,
}

#[derive(Clone, Default, Serialize, Type)]
pub(crate) struct ActivitySnapshot {
    revision: u64,
    items: Vec<Activity>,
}

#[derive(Default)]
struct Inner {
    snapshot: ActivitySnapshot,
    publisher: Option<mpsc::Sender<ActivitySnapshot>>,
}

#[derive(Default)]
pub(crate) struct ActivityRegistry(Mutex<Inner>);
static REGISTRY: OnceLock<Arc<ActivityRegistry>> = OnceLock::new();

pub(crate) fn init(app: &AppHandle) {
    let registry = REGISTRY.get_or_init(Default::default);
    app.manage(registry.clone());
    let (tx, rx) = mpsc::channel();
    registry.0.lock().unwrap().publisher = Some(tx);
    let handle = app.clone();
    std::thread::spawn(move || {
        for snapshot in rx {
            let _ = handle.emit("background-activity-changed", snapshot);
        }
    });
}

impl ActivityRegistry {
    fn replace(&self, kind: Option<CliKind>, rows: Vec<Activity>) {
        let mut inner = self.0.lock().unwrap();
        let snapshot = &mut inner.snapshot;
        if snapshot.items.iter().filter(|a| a.kind == kind).eq(rows.iter()) {
            return;
        }
        snapshot.items.retain(|a| a.kind != kind);
        snapshot.items.extend(rows);
        snapshot.items.sort_by_key(|a| a.started_ms);
        snapshot.revision += 1;
        if let Some(tx) = &inner.publisher {
            let _ = tx.send(inner.snapshot.clone());
        }
    }
}

pub(crate) fn publish(kind: Option<CliKind>, mut rows: Vec<Activity>) {
    if let Some(registry) = REGISTRY.get() {
        rows.sort_by_key(|a| (a.started_ms, a.id.clone()));
        registry.replace(kind, rows);
    }
}

#[tauri::command]
#[specta::specta]
pub(crate) fn get_background_activity(app: AppHandle) -> ActivitySnapshot {
    app.state::<Arc<ActivityRegistry>>().0.lock().unwrap().snapshot.clone()
}

fn targets(snapshot: &ActivitySnapshot, id: Option<&str>) -> Vec<(CliKind, u64)> {
    snapshot.items.iter().filter(|a| id.is_none_or(|id| id == a.id))
        .filter_map(|a| Some((a.kind?, a.id.strip_prefix("cli:")?.parse().ok()?))).collect()
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn stop_background_activity(app: AppHandle, id: String) -> Result<ActivitySnapshot, String> {
    let snapshot = get_background_activity(app.clone());
    if let Some((kind, instance)) = targets(&snapshot, Some(&id)).first() {
        pool::stop_temporary(*kind, Some(*instance));
    } else if snapshot.items.iter().any(|a| a.kind.is_none() && a.id == id) {
        if let Some(generation) = id.strip_prefix("mic:").and_then(|s| s.parse().ok()) {
            let audio = app.try_state::<Arc<AudioRecordingManager>>()
                .ok_or_else(|| "Audio manager is starting".to_string())?.inner().clone();
            tauri::async_runtime::spawn_blocking(move || audio.stop_always_on_temporarily(generation))
                .await.map_err(|e| e.to_string())?;
        }
    }
    Ok(get_background_activity(app))
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn stop_all_background_clis(app: AppHandle) -> Result<ActivitySnapshot, String> {
    pool::stop_instances(&targets(&get_background_activity(app.clone()), None));
    Ok(get_background_activity(app))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revisions_deduplicate_and_stop_all_excludes_capture() {
        let registry = ActivityRegistry::default();
        let mic = Activity {
            id: "mic:2".into(), kind: None, state: ActivityState::Ready,
            trigger: Trigger::AppStart, started_ms: 0, started_by: None, profile: None,
            active_owner: None, policies: vec![], pid: None, ram_bytes: None,
        };
        registry.replace(None, vec![mic.clone()]);
        registry.replace(None, vec![mic.clone()]);
        registry.replace(Some(CliKind::Codex), vec![Activity {
            id: "cli:4".into(), kind: Some(CliKind::Codex), ..mic
        }]);
        let inner = registry.0.lock().unwrap();
        assert_eq!(inner.snapshot.revision, 2);
        assert_eq!(targets(&inner.snapshot, None), vec![(CliKind::Codex, 4)]);
        assert!(targets(&inner.snapshot, Some("cli:3")).is_empty());
    }
}
