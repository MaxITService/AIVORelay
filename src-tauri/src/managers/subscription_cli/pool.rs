//! One process slot per active owner, one shared idle process per CLI.
//! All IO, task launches and drops of pending leases happen outside POOLS.
use super::codex::{check_login_with, codex_path, Session};
use crate::managers::astra_stt::{BASE_TIMEOUT_SECS, MAX_AUDIO_SECS};
use crate::background_activity::{publish, Activity, ActivityState, Retention};
use crate::settings::{AstraCodexProcessMode, CliKind};
use std::sync::atomic::{AtomicU64, Ordering};

fn next_instance() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
use anyhow::{anyhow, bail, Result};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::{oneshot, Notify};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

const WARMUP_TIMEOUT: Duration = Duration::from_secs(60);
const UNCLAIMED_TTL: Duration = Duration::from_secs(MAX_AUDIO_SECS as u64 + BASE_TIMEOUT_SECS);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Owner {
    Astra,
    PostProcess,
    /// Gemini speech-to-text through Antigravity: its own slot and policy.
    GeminiStt,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct WarmKey {
    pub owner: Owner,
    pub recording_id: u64,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct SessionSpec {
    kind: CliKind,
    exe_generation: u64,
    pub(super) model: String,
    pub(super) instructions: String,
    text: bool,
    deferred: bool,
}

pub(crate) fn text_key(recording_id: u64) -> WarmKey {
    WarmKey { owner: Owner::PostProcess, recording_id }
}

impl SessionSpec {
    pub fn text(kind: CliKind, model: String, system: Option<String>, deferred: bool) -> Self {
        let instructions = system.filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "Process the supplied text as instructed. Return only the result.".into());
        Self { text: true, deferred, ..Self::new(kind, model, instructions) }
    }

    pub fn new(kind: CliKind, model: String, instructions: String) -> Self {
        Self { kind, model, instructions, text: false, deferred: false, exe_generation: state(kind, |p| p.exe_generation) }
    }
}

#[derive(Clone, Copy, PartialEq, serde::Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Trigger {
    AppStart,
    SettingsChange,
    Dictation,
    OnDemand,
}

pub(crate) struct StartReason {
    pub owner: Owner,
    pub trigger: Trigger,
    pub profile: Option<String>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) enum ProcessMode {
    #[default]
    OnPress,
    IdleTimeout(Duration),
    Always,
}

impl ProcessMode {
    pub(crate) fn from_settings(mode: Option<AstraCodexProcessMode>, minutes: u32) -> Self {
        match mode {
            Some(AstraCodexProcessMode::Always) => Self::Always,
            Some(AstraCodexProcessMode::IdleTimeout) => Self::IdleTimeout(Duration::from_secs(
                u64::from(crate::settings::clamp_astra_codex_idle_timeout_minutes(minutes)) * 60)),
            _ => Self::OnPress,
        }
    }
}

#[derive(Default)]
struct Policy {
    enabled: bool,
    mode: ProcessMode,
    deadline: Option<Instant>,
    deadline_ms: Option<i64>,
    timer_generation: u64,
    armed: bool,
}

impl Policy {
    fn reset_timer(&mut self) {
        self.timer_generation += 1;
        self.deadline = None;
        self.deadline_ms = None;
    }

    fn wants_idle(&self) -> bool {
        self.enabled && (self.mode == ProcessMode::Always || self.armed)
    }
}

enum Worker {
    Codex(Session),
    Antigravity(super::acp::Session),
    Claude(super::claude::Session),
    #[cfg(test)]
    Fake(CancellationToken, usize),
}

impl Worker {
    fn exited(&self) -> CancellationToken {
        match self {
            Self::Antigravity(s) => s.exited(),
            Self::Claude(s) => s.exited(),
            Self::Codex(s) => s.exited(),
            #[cfg(test)]
            Self::Fake(exit, _) => exit.clone(),
        }
    }

    fn compatible(&mut self) -> bool {
        match self {
            Self::Antigravity(s) => s.compatible(),
            Self::Claude(s) => s.compatible(),
            Self::Codex(s) => s.is_alive() && s.same_binary() && codex_path().ok().as_ref() == Some(&s.executable),
            #[cfg(test)]
            Self::Fake(exit, _) => !exit.is_cancelled(),
        }
    }

    async fn start_thread(&mut self, spec: &SessionSpec) -> Result<String> {
        match self {
            Self::Antigravity(s) => Ok(s.prepare(&spec.model).await.map_err(super::codex::TextError)?),
            Self::Claude(_) => bail!("Claude has no thread"),
            Self::Codex(s) if spec.text => s.start_text_thread(spec).await,
            Self::Codex(s) => s.start_thread(&spec.instructions).await,
            #[cfg(test)]
            Self::Fake(_, next) => {
                *next += 1;
                Ok(next.to_string())
            }
        }
    }
}

struct Prepared {
    worker: Worker,
    session_id: Option<String>,
    spec: SessionSpec,
}

struct Pending<T> {
    id: u64,
    cancel: CancellationToken,
    result: oneshot::Receiver<Result<T>>,
}

impl<T> Pending<T> {
    fn new(id: u64) -> (Self, oneshot::Sender<Result<T>>) {
        let (tx, result) = oneshot::channel();
        (Self { id, cancel: CancellationToken::new(), result }, tx)
    }
}

impl<T> Drop for Pending<T> {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

struct Active {
    reason: StartReason,
    drain: bool,
}

#[derive(Default)]
struct AstraRetention {
    cooldown_until_ms: Option<i64>,
    waiting_for_dictation: bool,
}

impl AstraRetention {
    fn cooling_down(&self, now_ms: i64) -> bool {
        self.cooldown_until_ms.is_some_and(|until| until > now_ms)
    }
}

#[derive(Default)]
struct Pool {
    #[cfg(test)]
    fake: bool,
    processes: HashMap<u64, Activity>,
    one_shots: std::collections::HashSet<u64>,
    refill_reason: Option<(Owner, Trigger)>,
    policies: HashMap<Owner, Policy>,
    astra_retention: Option<AstraRetention>,
    astra_primary_attempts: usize,
    idle: Option<(u64, Worker)>,
    refill: Option<Pending<Worker>>,
    pending: HashMap<WarmKey, (SessionSpec, Pending<Lease>)>,
    active: HashMap<u64, Active>,
    next_id: u64,
    stop_generation: u64,
    exe_generation: u64,
    paused_until_press: bool,
    shut_down: bool,
    signed_out: bool,
    text_signed_out: bool,
    refill_failed: bool,
}

static POOLS: LazyLock<Mutex<HashMap<CliKind, Pool>>> = LazyLock::new(Default::default);
static AVAILABLE: Notify = Notify::const_new();

fn state<T>(kind: CliKind, f: impl FnOnce(&mut Pool) -> T) -> T {
    let mut pools = POOLS.lock().unwrap_or_else(|e| e.into_inner());
    let pool = pools.entry(kind).or_default();
    let result = f(pool);
    pool.publish_activity(kind);
    result
}

struct Reservation {
    kind: CliKind,
    id: u64,
    generation: u64,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let owner = state(self.kind, |p| p.active.remove(&self.id).map(|a| a.reason.owner));
        if let Some(owner) = owner {
            AVAILABLE.notify_waiters();
            reconcile(self.kind, Some(owner));
        }
    }
}

pub(crate) struct Lease {
    prepared: Prepared,
    reservation: Reservation,
}

impl Lease {
    pub async fn run_acp(&mut self, system: Option<&str>, user: &str, stream: bool,
        tx: &tokio::sync::mpsc::Sender<Option<String>>,
    ) -> Result<(String, Option<std::time::Instant>, bool, Option<String>), super::catalog::CliError> {
        let Worker::Antigravity(session) = &mut self.prepared.worker else {
            return Err(super::catalog::CliError::Unsafe);
        };
        let id = self.prepared.session_id.as_deref().ok_or(super::catalog::CliError::Unsafe)?;
        let (text, first, truncated) = session.run_text(id, system, user, stream, tx).await?;
        Ok((text, first, truncated, session.model()))
    }

    pub async fn run_acp_audio(&mut self, system: Option<&str>, wav: &[u8])
        -> Result<(String, bool), super::catalog::CliError>
    {
        let Worker::Antigravity(session) = &mut self.prepared.worker else {
            return Err(super::catalog::CliError::Unsafe);
        };
        let id = self.prepared.session_id.as_deref().ok_or(super::catalog::CliError::Unsafe)?;
        session.run_audio(id, system, wav).await
    }

    pub async fn run_claude(self, system: Option<&str>, user: &str, stream: bool,
        tx: &tokio::sync::mpsc::Sender<Option<String>>,
    ) -> Result<(String, Option<std::time::Instant>, bool, Option<String>), super::catalog::CliError> {
        let Worker::Claude(session) = self.prepared.worker else {
            return Err(super::catalog::CliError::Unsafe);
        };
        // Keep the reservation until the sole turn exits, then refill on demand.
        session.run_text(system, user, stream, tx).await
    }

    pub fn text(&mut self) -> Result<(&mut Session, &str)> {
        if !self.prepared.spec.text || !self.prepared.worker.compatible() {
            bail!("Codex worker changed");
        }
        self.audio()
    }

    pub fn audio(&mut self) -> Result<(&mut Session, &str)> {
        let id = self.prepared.session_id.as_deref().ok_or_else(|| anyhow!("Missing Codex thread"))?;
        match &mut self.prepared.worker {
            Worker::Codex(s) => Ok((s, id)),
            Worker::Antigravity(_) => bail!("Antigravity has no audio"),
            Worker::Claude(_) => bail!("Claude has no audio"),
            #[cfg(test)]
            Worker::Fake(..) => bail!("Fake worker has no audio"),
        }
    }
}

enum Source {
    Idle(Worker),
    Refill(Pending<Worker>),
    Cold,
}

// Register after spawn, before initialize. The supervisor owns removal even
// when initialization is cancelled or the reservation has already been dropped.
pub(super) fn spawned(kind: CliKind, instance: Option<u64>, pid: Option<u32>, exited: CancellationToken) -> u64 {
    let id = instance.unwrap_or_else(next_instance);
    state(kind, |p| {
        let (owner, trigger, profile) = if instance.is_none() {
            p.one_shots.insert(id);
            (Owner::Astra, Trigger::OnDemand, None)
        } else if let Some(active) = p.active.get(&id) {
            (active.reason.owner, active.reason.trigger, active.reason.profile.clone())
        } else {
            let (owner, trigger) = p.refill_reason.unwrap_or((Owner::Astra, Trigger::AppStart));
            (owner, trigger, None)
        };
        p.processes.insert(id, Activity {
            id: format!("cli:{id}"), kind: Some(kind), state: ActivityState::Starting,
            trigger, started_ms: chrono::Utc::now().timestamp_millis(), started_by: Some(owner),
            profile, active_owner: Some(owner), policies: vec![], pid, ram_bytes: None,
        });
    });
    tauri::async_runtime::spawn(async move {
        exited.cancelled().await;
        drop(state(kind, |p| {
            p.processes.remove(&id);
            p.one_shots.remove(&id);
            p.exit(id)
        }));
    });
    id
}

pub(super) fn one_shot_ready(id: u64) {
    state(CliKind::Codex, |p| {
        if let Some(row) = p.processes.get_mut(&id) {
            if row.state == ActivityState::Starting { row.state = ActivityState::Busy; }
        }
    });
}

impl Pool {
    fn phase(&mut self, id: u64, phase: ActivityState) {
        if let Some(row) = self.processes.get_mut(&id) {
            row.state = phase;
        }
    }

    fn publish_activity(&mut self, kind: CliKind) {
        for (&id, row) in &mut self.processes {
            if self.one_shots.contains(&id) { continue; }
            let active = self.active.get(&id);
            row.active_owner = active.map(|a| a.reason.owner);
            let idle = self.idle.as_ref().is_some_and(|w| w.0 == id);
            let refill = self.refill.as_ref().is_some_and(|r| r.id == id);
            if idle {
                row.state = ActivityState::Idle;
            } else if active.map_or(!refill, |a| a.drain) {
                row.state = ActivityState::Stopping;
            }
            row.policies.clear();
            if self.paused_until_press || row.state == ActivityState::Stopping { continue; }
            for owner in [Owner::Astra, Owner::PostProcess, Owner::GeminiStt] {
                let Some(policy) = self.policies.get(&owner) else { continue };
                if owner == Owner::Astra
                    && self.astra_retention.as_ref().is_some_and(|r| r.waiting_for_dictation || !policy.enabled)
                {
                    continue;
                }
                if !policy.wants_idle() && row.active_owner != Some(owner) { continue; }
                if owner != Owner::Astra && self.text_signed_out { continue; }
                let (mode, minutes) = match policy.mode {
                    ProcessMode::Always => (AstraCodexProcessMode::Always, None),
                    ProcessMode::OnPress => (AstraCodexProcessMode::OnPress, None),
                    ProcessMode::IdleTimeout(d) => (AstraCodexProcessMode::IdleTimeout, Some((d.as_secs() / 60) as u32)),
                };
                row.policies.push(Retention { owner, mode, minutes, deadline_ms: policy.deadline_ms });
            }
        }
        publish(Some(kind), self.processes.values().cloned().collect());
    }

    fn wants_idle(&self) -> bool {
        !self.shut_down && !self.paused_until_press && !self.signed_out
            && self.policies.keys().any(|&owner| self.owner_wants_idle(owner))
    }

    fn owner_wants_idle(&self, owner: Owner) -> bool {
        let allowed = match owner {
            Owner::Astra => !self.astra_retention.as_ref().is_some_and(|r| r.waiting_for_dictation),
            _ => !self.text_signed_out,
        };
        allowed && self.policies.get(&owner).is_some_and(Policy::wants_idle)
    }

    fn refill_owner(&self) -> Option<Owner> {
        let can_refill = |owner| self.owner_wants_idle(owner)
            && (owner != Owner::Astra || self.astra_primary_attempts == 0);
        self.refill_reason.map(|(owner, _)| owner).filter(|&owner| can_refill(owner))
            .or_else(|| [Owner::Astra, Owner::PostProcess, Owner::GeminiStt].into_iter().find(|&owner| can_refill(owner)))
    }

    fn configure_astra(
        &mut self, mode: ProcessMode, selected: bool, cooldown_until_ms: Option<i64>,
        trigger: Trigger, now_ms: i64,
    ) -> bool {
        if self.shut_down || (self.astra_retention.is_none() && trigger != Trigger::AppStart) {
            return false;
        }
        let retention = self.astra_retention.get_or_insert_with(AstraRetention::default);
        let was_waiting = retention.waiting_for_dictation;
        retention.cooldown_until_ms = cooldown_until_ms;
        let cooling_down = retention.cooling_down(now_ms);
        // A cooldown saved before a restart may have elapsed while the app was
        // closed. Its primary route still needs a dictation before prestarting.
        retention.waiting_for_dictation |= cooling_down
            || (trigger == Trigger::AppStart && cooldown_until_ms.is_some());
        let waiting = retention.waiting_for_dictation;
        let changed = self.policies.get(&Owner::Astra)
            .is_none_or(|policy| policy.enabled != selected || policy.mode != mode);
        if changed {
            self.configure(Owner::Astra, mode, selected);
            if self.refill.is_none() && self.owner_wants_idle(Owner::Astra) {
                self.refill_reason = Some((Owner::Astra, trigger));
            }
        }
        if waiting && (changed || !was_waiting) {
            if let Some(policy) = self.policies.get_mut(&Owner::Astra) {
                policy.reset_timer();
                policy.armed = false;
            }
        }
        changed || was_waiting != waiting
    }

    /// Only a recording that can use the primary account rearms its retention.
    fn astra_dictation(&mut self, now_ms: i64) -> bool {
        let Some(retention) = self.astra_retention.as_mut() else { return true };
        if retention.cooling_down(now_ms) {
            return false;
        }
        retention.waiting_for_dictation = false;
        true
    }

    fn busy(&self, owner: Owner) -> bool {
        self.active.values().any(|a| a.reason.owner == owner)
    }

    fn auth_restored(&mut self, owner: Owner) {
        match owner {
            Owner::Astra => self.signed_out = false,
            Owner::PostProcess | Owner::GeminiStt => self.text_signed_out = false,
        }
        self.refill_failed = false;
    }

    fn press(&mut self, owner: Owner) {
        if self.shut_down {
            return;
        }
        if self.refill.is_none() { self.refill_reason = Some((owner, Trigger::Dictation)); }
        self.paused_until_press = false;
        self.signed_out = false;
        if owner != Owner::Astra { self.text_signed_out = false; }
        self.refill_failed = false;
        let policy = self.policies.entry(owner).or_default();
        policy.reset_timer();
        policy.armed = policy.enabled && matches!(policy.mode, ProcessMode::IdleTimeout(_));
    }

    fn configure(&mut self, owner: Owner, mode: ProcessMode, enabled: bool) {
        if self.shut_down {
            return;
        }
        let policy = self.policies.entry(owner).or_default();
        policy.reset_timer();
        policy.armed = !self.paused_until_press && enabled && policy.wants_idle()
            && matches!(mode, ProcessMode::IdleTimeout(_));
        policy.enabled = enabled;
        policy.mode = mode;
        self.refill_failed = false;
    }

    fn timer(&mut self, owner: Owner) -> Option<(u64, Instant)> {
        if self.busy(owner) || self.shut_down || self.paused_until_press {
            return None;
        }
        let policy = self.policies.get_mut(&owner)?;
        let ProcessMode::IdleTimeout(duration) = policy.mode else { return None };
        if !policy.armed || policy.deadline.is_some() {
            return None;
        }
        let deadline = Instant::now() + duration;
        policy.deadline = Some(deadline);
        policy.deadline_ms = Some(chrono::Utc::now().timestamp_millis() + duration.as_millis() as i64);
        Some((policy.timer_generation, deadline))
    }

    fn expire(&mut self, owner: Owner, generation: u64) -> bool {
        let Some(policy) = self.policies.get_mut(&owner) else { return false };
        if policy.timer_generation != generation || policy.deadline.is_none() {
            return false;
        }
        policy.reset_timer();
        policy.armed = false;
        true
    }

    fn reserve(&mut self, kind: CliKind, reason: StartReason) -> (Reservation, Source) {
        self.policies.entry(reason.owner).or_default().reset_timer();
        self.next_id = next_instance();
        let (id, source) = if let Some((id, worker)) = self.idle.take() {
            (id, Source::Idle(worker))
        } else if let Some(refill) = self.refill.take() {
            (refill.id, Source::Refill(refill))
        } else {
            (self.next_id, Source::Cold)
        };
        self.phase(id, ActivityState::Starting);
        self.active.insert(id, Active { reason, drain: self.paused_until_press });
        (Reservation { kind, id, generation: self.exe_generation }, source)
    }

    fn accepts(&self, id: u64, generation: u64) -> bool {
        self.wants_idle() && self.idle.is_none() && generation == self.exe_generation
            && self.active.get(&id).is_some_and(|a| !a.drain)
    }

    fn stop(&mut self, instance: Option<u64>) -> bool {
        if self.shut_down || instance.is_some_and(|id| {
            !self.active.contains_key(&id) && self.idle.as_ref().map(|w| w.0) != Some(id)
                && self.refill.as_ref().map(|r| r.id) != Some(id)
        }) {
            return false;
        }
        self.paused_until_press = true;
        self.stop_generation += 1;
        for policy in self.policies.values_mut() {
            policy.reset_timer();
            policy.armed = false;
        }
        for (&id, active) in &mut self.active {
            if instance.is_none_or(|target| target == id) {
                active.drain = true;
            }
        }
        true
    }

    fn stop_snapshot(&mut self, kind: CliKind, targets: &[(CliKind, u64)])
        -> (Option<(u64, Worker)>, Option<Pending<Worker>>)
    {
        let selected = |id| targets.contains(&(kind, id));
        // Preserve other workers, including reservations made after the snapshot.
        // Already draining workers must not rearm the pool after the last stop.
        let keep_running = self.active.iter().any(|(id, active)| !active.drain && !selected(*id))
            || self.idle.as_ref().is_some_and(|w| !selected(w.0))
            || self.refill.as_ref().is_some_and(|r| !selected(r.id));
        for &(_, id) in targets.iter().filter(|(k, _)| *k == kind) {
            if self.one_shots.contains(&id) {
                self.phase(id, ActivityState::Stopping);
            } else if self.processes.contains_key(&id) {
                if keep_running {
                    if let Some(active) = self.active.get_mut(&id) { active.drain = true; }
                } else {
                    self.stop(Some(id));
                }
            }
        }
        let idle = self.idle.take_if(|w| selected(w.0));
        let refill = self.refill.take_if(|r| selected(r.id));
        (idle, refill)
    }

    fn retire(&mut self) -> (Option<(u64, Worker)>, Option<Pending<Worker>>) {
        (self.idle.take(), self.refill.take())
    }

    // A receiver taken by checkout belongs to the lease now. A replaced
    // refill must not consume the replacement's result or mark it failed.
    fn finish_refill(&mut self, id: u64) -> Option<(Pending<Worker>, Option<Worker>)> {
        if self.refill.as_ref()?.id != id {
            return None;
        }
        let mut refill = self.refill.take()?;
        let mut worker = refill.result.try_recv().ok().and_then(Result::ok);
        if self.wants_idle() && self.idle.is_none() {
            if let Some(ready) = worker.take_if(|w| !w.exited().is_cancelled()) {
                self.idle = Some((id, ready));
            } else {
                self.refill_failed = true;
            }
        }
        Some((refill, worker))
    }

    fn exit(&mut self, id: u64) -> Option<(u64, Worker)> {
        if self.idle.as_ref().is_some_and(|(current, w)| *current == id && w.exited().is_cancelled()) {
            self.refill_failed = true;
            self.idle.take()
        } else {
            None
        }
    }
}

pub(crate) fn text_auth_failed(kind: CliKind) {
    super::CHECKS.invalidate(super::status::CliSurface::PostProcessing);
    if kind == CliKind::Antigravity {
        super::CHECKS.invalidate(super::status::CliSurface::GeminiStt);
    }
    state(kind, |p| p.text_signed_out = true);
}

pub(crate) fn auth_restored(kind: CliKind, owner: Owner) {
    state(kind, |p| p.auth_restored(owner));
    reconcile(kind, None);
}

pub(crate) fn configure(kind: CliKind, owner: Owner, mode: ProcessMode, enabled: bool, trigger: Trigger) {
    state(kind, |p| {
        p.configure(owner, mode, enabled);
        if enabled && p.refill.is_none() { p.refill_reason = Some((owner, trigger)); }
    });
    reconcile(kind, Some(owner));
}

pub(crate) fn configure_astra(
    mode: ProcessMode, selected: bool, cooldown_until_ms: Option<i64>, trigger: Trigger,
) {
    let kind = CliKind::Codex;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let Some((retired, pending)) = state(kind, |p| {
        if !p.configure_astra(mode, selected, cooldown_until_ms, trigger, now_ms) {
            return None;
        }
        let retired = (!p.wants_idle()).then(|| p.retire());
        let pending = (!selected || p.astra_retention.as_ref().is_some_and(|r| r.cooling_down(now_ms)))
            .then(|| p.pending.extract_if(|key, _| key.owner == Owner::Astra).collect::<Vec<_>>());
        Some((retired, pending))
    }) else { return };
    drop(retired);
    drop(pending);
    reconcile(kind, Some(Owner::Astra));
}

/// Hold Astra-only refills until the route has recorded any resulting cooldown.
pub(crate) struct AstraPrimaryAttempt;

impl AstraPrimaryAttempt {
    pub(crate) fn begin(dictation: bool) -> Self {
        state(CliKind::Codex, |p| {
            p.astra_primary_attempts += 1;
            if dictation && p.astra_retention.as_ref().is_some_and(|r| r.waiting_for_dictation)
                && p.astra_dictation(chrono::Utc::now().timestamp_millis())
            {
                p.press(Owner::Astra);
            }
        });
        Self
    }
}

impl Drop for AstraPrimaryAttempt {
    fn drop(&mut self) {
        state(CliKind::Codex, |p| p.astra_primary_attempts -= 1);
        reconcile(CliKind::Codex, Some(Owner::Astra));
    }
}

pub(crate) fn stop_instances(targets: &[(CliKind, u64)]) {
    let mut pools = POOLS.lock().unwrap_or_else(|e| e.into_inner());
    let mut retired = Vec::new();
    for (&kind, pool) in pools.iter_mut() {
        retired.push(pool.stop_snapshot(kind, targets));
        pool.publish_activity(kind);
    }
    drop(pools);
    drop(retired);
}

pub(crate) fn invalidate_codex_path() {
    invalidate_path(CliKind::Codex);
}

pub(super) fn invalidate_path(kind: CliKind) {
    drop(state(kind, |p| {
        p.exe_generation += 1;
        p.text_signed_out = false;
        p.signed_out = false;
        p.refill_failed = false;
        (p.retire(), std::mem::take(&mut p.pending))
    }));
    AVAILABLE.notify_waiters();
    reconcile(kind, None);
}

pub(crate) fn shutdown_all() {
    for kind in [CliKind::Codex, CliKind::Claude, CliKind::Antigravity] {
        drop(state(kind, |p| {
            p.shut_down = true;
            (p.retire(), std::mem::take(&mut p.pending))
        }));
    }
    AVAILABLE.notify_waiters();
    // Global child supervision also closes checked-out and one-shot workers.
    super::child::shutdown();
}

fn reconcile(kind: CliKind, released: Option<Owner>) {
    let (timer, retired, launch) = state(kind, |p| {
        let timer = released.and_then(|owner| p.timer(owner).map(|t| (owner, t)));
        let retired = (!p.wants_idle()).then(|| p.retire());
        let launch = if p.wants_idle() && !p.refill_failed
            && p.idle.is_none() && p.refill.is_none() && p.active.is_empty() && p.pending.is_empty()
        {
            p.refill_owner().map(|owner| {
                if p.refill_reason.is_none_or(|(previous, _)| previous != owner) {
                    p.refill_reason = Some((owner, Trigger::SettingsChange));
                }
                p.next_id = next_instance();
                let (pending, tx) = Pending::new(p.next_id);
                let launch = (pending.id, p.exe_generation, pending.cancel.clone(), tx);
                p.refill = Some(pending);
                launch
            })
        } else {
            None
        };
        (timer, retired, launch)
    });
    drop(retired);
    if let Some((owner, (generation, deadline))) = timer {
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep_until(deadline).await;
            if state(kind, |p| p.expire(owner, generation)) {
                reconcile(kind, None);
            }
        });
    }
    if let Some((id, generation, cancel, tx)) = launch {
        tauri::async_runtime::spawn(async move {
            let result = tokio::select! {
                _ = cancel.cancelled() => return,
                r = tokio::time::timeout(WARMUP_TIMEOUT, start(kind, generation, id, None, None)) =>
                    r.unwrap_or_else(|_| Err(anyhow!("Codex refill timed out"))),
            };
            // Checkout can take the receiver at any point, including before send.
            if tx.send(result).is_err() {
                return;
            }
            drop(state(kind, |p| p.finish_refill(id)));
        });
    }
}

async fn start(
    kind: CliKind, generation: u64, id: u64, model: Option<&str>, idle: Option<(Worker, &mut Reservation)>,
) -> Result<Worker> {
    #[cfg(test)]
    if state(kind, |p| p.fake) {
        return Ok(idle.map(|(worker, _)| worker).unwrap_or_else(|| Worker::Fake(CancellationToken::new(), 0)));
    }
    let audio = state(kind, |p| p.active.get(&id).map_or_else(
        || p.refill_reason.is_some_and(|(owner, _)| owner == Owner::Astra),
        |a| a.reason.owner == Owner::Astra));
    let exe = if audio {
        codex_path()?
    } else {
        let exe = super::resolved(kind).map_err(super::codex::TextError)?;
        super::CHECKS.text_capabilities(kind, &exe, &super::child::StatusRunner).await
            .map_err(super::codex::TextError)?;
        exe.path
    };
    let login = if audio { check_login_with(&exe).await.map(Some) } else { Ok(None) };
    state(kind, |p| {
        if audio && p.exe_generation == generation && (p.active.contains_key(&id)
            || p.refill.as_ref().is_some_and(|r| r.id == id))
        {
            p.signed_out = login.is_err();
        }
    });
    let checked = login?;
    let id = if let Some((mut worker, slot)) = idle {
        let suitable = match &worker {
            Worker::Claude(s) => model == Some(s.model.as_str()),
            Worker::Codex(s) => audio || s.supports_text(),
            _ => true,
        };
        if suitable && worker.compatible() {
            return Ok(worker);
        }
        // The dead idle child's exit or Stop must not target its replacement.
        state(kind, |p| {
            let active = p.active.remove(&id).expect("reserved idle process");
            p.next_id = next_instance();
            slot.id = p.next_id;
            p.active.insert(slot.id, active);
            slot.id
        })
    } else {
        id
    };
    if kind == CliKind::Antigravity {
        let session = super::acp::Session::start(&exe).await.map_err(super::codex::TextError)?;
        spawned(kind, Some(id), session.pid(), session.exited());
        return Ok(Worker::Antigravity(session));
    }
    if kind == CliKind::Claude {
        let default_model = || super::CONFIG.read().unwrap().as_ref().map(|c| c.claude_model.clone()).unwrap_or_default();
        let model = model.map(str::to_owned).unwrap_or_else(default_model);
        let session = super::claude::Session::start(&exe, &model).await.map_err(super::codex::TextError)?;
        spawned(kind, Some(id), session.pid(), session.exited());
        return Ok(Worker::Claude(session));
    }
    // Audio can reuse a running text worker. A new Astra process must start
    // independently of the text-only flags, even when both features are on.
    let mut session = if let Some(checked) = checked {
        Session::start(&checked, Some(id)).await?
    } else {
        Session::start_text(&exe, id).await?
    };
    session.audio_checked = audio;
    Ok(Worker::Codex(session))
}

async fn prepare(mut reservation: Reservation, source: Source, spec: SessionSpec) -> Result<Lease> {
    let id = reservation.id;
    let mut worker = match source {
        Source::Refill(mut refill) => {
            let worker = (&mut refill.result).await.map_err(|_| anyhow!("Codex refill stopped"))??;
            if !spec.text && matches!(&worker, Worker::Codex(s) if !s.audio_checked) {
                // A refill begun solely for text did not run Astra's sign-in check.
                check_login_with(&codex_path()?).await?;
            }
            if spec.kind == CliKind::Claude || (spec.text && matches!(&worker, Worker::Codex(s) if !s.supports_text())) {
                start(spec.kind, spec.exe_generation, id, Some(&spec.model), Some((worker, &mut reservation))).await?
            } else {
                worker
            }
        }
        other => {
            let idle = match other {
                Source::Idle(worker) => Some((worker, &mut reservation)),
                _ => None,
            };
            start(spec.kind, spec.exe_generation, id, Some(&spec.model), idle).await?
        }
    };
    if spec.text {
        if !text_enabled(spec.kind) { return Err(super::codex::TextError(super::catalog::CliError::Disabled).into()); }
        match &mut worker {
            Worker::Claude(_) | Worker::Antigravity(_) => {}
            Worker::Codex(s) => s.authorize_text().await?,
            #[cfg(test)]
            Worker::Fake(..) => {}
        }
    }
    let session_id = if spec.deferred || spec.kind == CliKind::Claude { None } else { Some(worker.start_thread(&spec).await?) };
    state(spec.kind, |p| p.phase(reservation.id, ActivityState::Ready));
    Ok(Lease { prepared: Prepared { worker, session_id, spec }, reservation })
}

fn text_enabled(kind: CliKind) -> bool {
    state(kind, |p| {
        #[cfg(test)]
        if p.fake { return true; }
        p.policies.get(&Owner::PostProcess).is_some_and(|policy| policy.enabled)
    })
}

pub(crate) fn begin(key: WarmKey, spec: SessionSpec, reason: StartReason) {
    let kind = spec.kind;
    if spec.text && !text_enabled(kind) { return; }
    let Some((reservation, source, id, cancel, tx)) = state(kind, |p| {
        if p.shut_down || spec.exe_generation != p.exe_generation {
            return None;
        }
        if matches!(reason.trigger, Trigger::Dictation) {
            if key.owner == Owner::Astra && !p.astra_dictation(chrono::Utc::now().timestamp_millis()) {
                return None;
            }
            p.press(key.owner);
        }
        if reason.owner != key.owner || p.busy(key.owner) || p.pending.keys().any(|k| k.owner == key.owner) {
            return None;
        }
        let (reservation, source) = p.reserve(kind, reason);
        // A reused process can serve multiple recordings. TTL identifies the
        // reservation, not the process or the (possibly reused) recording ID.
        let id = p.next_id;
        let (pending, tx) = Pending::new(id);
        let cancel = pending.cancel.clone();
        p.pending.insert(key, (spec.clone(), pending));
        Some((reservation, source, id, cancel, tx))
    }) else { return };
    let token = cancel.clone();
    tauri::async_runtime::spawn(async move {
        let result = tokio::select! {
            _ = token.cancelled() => return,
            r = tokio::time::timeout(WARMUP_TIMEOUT, prepare(reservation, source, spec)) =>
                r.unwrap_or_else(|_| Err(anyhow!("Codex warm-up timed out"))),
        };
        let failed = result.is_err();
        let _ = tx.send(result);
        if failed {
            remove_pending(kind, key, Some(id));
        }
    });
    tauri::async_runtime::spawn(async move {
        if wait_for_unclaimed_expiry(cancel).await {
            remove_pending(kind, key, Some(id));
        }
    });
}

async fn wait_for_unclaimed_expiry(cancel: CancellationToken) -> bool {
    tokio::select! {
        _ = cancel.cancelled() => false,
        _ = tokio::time::sleep(UNCLAIMED_TTL) => true,
    }
}

fn remove_pending(kind: CliKind, key: WarmKey, generation: Option<u64>) {
    let removed = state(kind, |p| {
        if generation.is_some_and(|g| p.pending.get(&key).map(|w| w.1.id) != Some(g)) {
            return None;
        }
        p.pending.remove(&key)
    });
    if removed.is_some() {
        drop(removed);
        reconcile(kind, None);
    }
}

pub(crate) fn release_unclaimed(key: WarmKey) {
    remove_pending(CliKind::Codex, key, None);
    if key.owner == Owner::PostProcess {
        remove_pending(CliKind::Claude, key, None);
    }
    if key.owner != Owner::Astra {
        remove_pending(CliKind::Antigravity, key, None);
    }
}

pub(crate) fn cancel_pending(owner: Owner) {
    cancel_kind(CliKind::Codex, owner);
    if owner == Owner::PostProcess {
        cancel_kind(CliKind::Claude, owner);
    }
    if owner != Owner::Astra {
        cancel_kind(CliKind::Antigravity, owner);
    }
}

pub(crate) fn cancel_kind(kind: CliKind, owner: Owner) {
    drop(state(kind, |p| p.pending.extract_if(|k, _| k.owner == owner).collect::<Vec<_>>()));
    reconcile(kind, None);
}

pub(crate) async fn acquire(
    key: Option<WarmKey>, spec: SessionSpec, reason: StartReason, cancel: CancellationToken,
) -> Result<Lease> {
    let (kind, generation) = (spec.kind, spec.exe_generation);
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(super::codex::TextError(super::catalog::CliError::Cancelled).into()),
        result = checkout(key, spec, reason) => {
            state(kind, |p| {
                p.ensure_current(generation)?;
                if let Ok(lease) = &result {
                    p.phase(lease.reservation.id, ActivityState::Busy);
                }
                Ok::<_, super::codex::TextError>(())
            })?;
            result
        },
    }
}

impl Pool {
    fn ensure_current(&self, generation: u64) -> Result<(), super::codex::TextError> {
        if self.shut_down || self.exe_generation != generation {
            return Err(super::codex::TextError(super::catalog::CliError::Cancelled));
        }
        Ok(())
    }
}

async fn checkout(key: Option<WarmKey>, spec: SessionSpec, reason: StartReason) -> Result<Lease> {
    let kind = spec.kind;
    if key.is_some_and(|k| k.owner != reason.owner) {
        bail!("Codex recording owner changed");
    }
    let pending = key.and_then(|key| state(kind, |p| p.pending.remove(&key)));
    if let Some((warm, mut pending)) = pending {
        if warm == spec || (warm.deferred && spec.text && warm.model == spec.model
            && warm.exe_generation == spec.exe_generation) {
            if let Ok(Ok(mut lease)) = (&mut pending.result).await {
                if warm.deferred && lease.prepared.worker.compatible() {
                    if kind != CliKind::Claude {
                        lease.prepared.session_id = Some(lease.prepared.worker.start_thread(&spec).await?);
                    }
                    lease.prepared.spec = spec.clone();
                }
                if lease.prepared.spec == spec && lease.prepared.worker.compatible()
                    && state(kind, |p| !p.shut_down && p.exe_generation == spec.exe_generation)
                {
                    return Ok(lease);
                }
            }
        }
    }
    let owner = reason.owner;
    let mut reason = Some(reason);
    loop {
        if spec.text && !text_enabled(kind) {
            return Err(super::codex::TextError(super::catalog::CliError::Disabled).into());
        }
        let notified = AVAILABLE.notified();
        let slot = state(kind, |p| {
            p.ensure_current(spec.exe_generation)?;
            Ok::<_, super::codex::TextError>((!p.busy(owner)).then(|| p.reserve(kind, reason.take().unwrap())))
        })?;
        if let Some((reservation, source)) = slot {
            return prepare(reservation, source, spec).await;
        }
        notified.await;
    }
}

pub(crate) async fn recycle(mut lease: Lease) {
    let Reservation { kind, id, generation } = lease.reservation;
    if !state(kind, |p| {
        p.phase(id, ActivityState::Releasing);
        p.accepts(id, generation)
    }) {
        return;
    }
    let Some(thread) = lease.prepared.session_id.take() else { return };
    match &mut lease.prepared.worker {
        Worker::Claude(_) => return,
        Worker::Antigravity(s) => {
            if !matches!(tokio::time::timeout(Duration::from_secs(5), s.close(&thread)).await, Ok(Ok(()))) {
                return;
            }
        }
        Worker::Codex(s) => {
            if s.unsubscribe(&thread).await.is_err() {
                return;
            }
        }
        #[cfg(test)]
        Worker::Fake(..) => tokio::task::yield_now().await,
    }
    if lease.prepared.worker.compatible() {
        let worker = lease.prepared.worker;
        drop(state(kind, |p| {
            if p.accepts(id, generation) && !worker.exited().is_cancelled() {
                p.idle = Some((id, worker));
                None
            } else {
                Some(worker)
            }
        }));
    }
}


// Pending.id is a reservation generation, not the process ID when reusing an idle worker.
#[cfg(test)]
async fn live_ready_worker(kind: CliKind, key: WarmKey) -> u64 {
    tokio::time::timeout(WARMUP_TIMEOUT, async {
        loop {
            let worker = state(kind, |p| {
                p.pending.get(&key)?;
                let (&id, _) = p.active.iter().find(|(_, a)| a.reason.owner == key.owner)?;
                Some((id, p.processes.get(&id).is_some_and(|row| row.state == ActivityState::Ready)))
            });
            let (id, ready) = worker.expect("prestart reservation failed");
            if ready { return id; }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.expect("prestart timeout")
}

#[cfg(test)]
#[path = "paid_codex.rs"]
mod paid_codex;

#[cfg(test)]
#[path = "paid_claude.rs"]
mod paid_claude;

#[cfg(test)]
#[path = "paid_dispatch.rs"]
mod paid_dispatch;

#[cfg(test)]
mod tests {
    use super::*;
    use Owner::{Astra, PostProcess};
    use ProcessMode::{Always, IdleTimeout, OnPress};

    const KIND: CliKind = CliKind::Codex;

    #[test]
    fn background_activity_shared_worker_keeps_origin_and_drains_on_stop() {
        let mut p = Pool::default();
        p.configure(Astra, Always, true);
        p.configure(PostProcess, Always, true);
        p.active.insert(7, Active { reason: reason(PostProcess), drain: false });
        p.processes.insert(7, Activity {
            id: "cli:7".into(), kind: Some(KIND), state: ActivityState::Busy,
            started_ms: 10, started_by: Some(Astra), trigger: Trigger::AppStart,
            active_owner: None, profile: None, pid: Some(42), ram_bytes: None, policies: vec![],
        });
        p.publish_activity(KIND);
        assert_eq!(p.processes.len(), 1);
        assert_eq!(p.processes[&7].policies.len(), 2);
        assert_eq!(p.processes[&7].active_owner, Some(PostProcess));
        assert_eq!(p.processes[&7].started_by, Some(Astra));
        assert!(!p.stop(Some(6)));
        assert!(p.stop(Some(7)));
        p.press(Astra);
        p.publish_activity(KIND);
        assert!(p.processes[&7].state == ActivityState::Stopping);
        assert!(!p.accepts(7, 0));
    }

    fn register_test_worker(p: &mut Pool, id: u64) {
        p.processes.insert(id, Activity {
            id: format!("cli:{id}"), kind: Some(KIND), state: ActivityState::Busy,
            started_ms: 10, started_by: Some(Astra), trigger: Trigger::Dictation,
            active_owner: None, profile: None, pid: None, ram_bytes: None, policies: vec![],
        });
    }

    #[test]
    fn background_activity_stop_all_excludes_new_workers_and_stale_ids() {
        let mut p = Pool::default();
        p.configure(Astra, Always, true);
        for id in [1, 2] { register_test_worker(&mut p, id); }
        p.active.insert(1, Active { reason: reason(Astra), drain: false });
        p.idle = Some((2, Worker::Fake(CancellationToken::new(), 0)));
        assert!(p.stop_snapshot(KIND, &[(KIND, 1), (KIND, 3)]).0.is_none());
        assert!(p.active[&1].drain);
        assert!(p.wants_idle());
        assert_eq!(p.stop_snapshot(KIND, &[(KIND, 1), (KIND, 2)]).0.unwrap().0, 2);
        assert!(p.paused_until_press);
    }

    #[tokio::test(start_paused = true)]
    async fn single_stop_preserves_other_idle_worker_and_timer_until_last_stop() {
        let mut p = Pool::default();
        p.configure(PostProcess, IdleTimeout(Duration::from_secs(60)), true);
        p.press(PostProcess);
        let (_, deadline) = p.timer(PostProcess).unwrap();
        for id in [1, 2] { register_test_worker(&mut p, id); }
        p.active.insert(1, Active { reason: reason(Astra), drain: false });
        p.idle = Some((2, Worker::Fake(CancellationToken::new(), 0)));
        assert!(p.stop_snapshot(KIND, &[(KIND, 1)]).0.is_none());
        assert!(p.active[&1].drain && p.wants_idle());
        assert_eq!(p.policies[&PostProcess].deadline, Some(deadline));
        assert_eq!(p.stop_snapshot(KIND, &[(KIND, 2)]).0.unwrap().0, 2);
        assert!(p.paused_until_press);
    }

    #[test]
    fn stopping_busy_workers_individually_pauses_only_after_the_last_one() {
        let mut p = Pool::default();
        p.configure(PostProcess, Always, true);
        for (id, owner) in [(1, Astra), (2, PostProcess)] {
            register_test_worker(&mut p, id);
            p.active.insert(id, Active { reason: reason(owner), drain: false });
        }
        drop(p.stop_snapshot(KIND, &[(KIND, 1)]));
        assert!(!p.accepts(1, 0));
        assert!(p.accepts(2, 0));
        drop(p.stop_snapshot(KIND, &[(KIND, 2)]));
        assert!(p.paused_until_press && p.active[&2].drain);
    }

    fn stop_test_worker(id: u64) {
        state(KIND, |p| register_test_worker(p, id));
        stop_instances(&[(KIND, id)]);
        assert!(state(KIND, |p| p.active[&id].drain));
    }

    fn reason(owner: Owner) -> StartReason {
        StartReason { owner, trigger: Trigger::Dictation, profile: Some("example".into()) }
    }

    fn key(owner: Owner) -> WarmKey {
        WarmKey { owner, recording_id: 7 }
    }

    fn spec(prompt: &str) -> SessionSpec {
        SessionSpec::new(KIND, "astra".into(), prompt.into())
    }

    #[test]
    fn astra_always_mode_survives_switching_to_api_and_back() {
        let mut p = Pool::default();
        assert!(p.configure_astra(Always, false, None, Trigger::AppStart, 10));
        assert!(!p.wants_idle());
        assert!(p.configure_astra(Always, true, None, Trigger::SettingsChange, 10));
        assert!(p.wants_idle());
        assert!(p.configure_astra(Always, false, None, Trigger::SettingsChange, 10));
        assert!(!p.wants_idle());
        assert!(p.policies[&Astra].mode == Always);
    }

    #[test]
    fn astra_cooldown_waits_for_dictation_after_expiry() {
        for starts_during_cooldown in [false, true] {
            let mut p = Pool::default();
            let initial_cooldown = starts_during_cooldown.then_some(100);
            assert!(p.configure_astra(Always, true, initial_cooldown, Trigger::AppStart, 10));
            assert_eq!(p.wants_idle(), !starts_during_cooldown);
            if !starts_during_cooldown {
                assert!(p.configure_astra(Always, true, Some(100), Trigger::SettingsChange, 20));
            }
            assert!(!p.wants_idle());
            assert!(!p.astra_dictation(99));

            p.auth_restored(Astra);
            p.press(PostProcess);
            assert!(!p.configure_astra(Always, true, Some(100), Trigger::SettingsChange, 101));
            assert!(!p.wants_idle());

            assert!(p.astra_dictation(101));
            p.press(Astra);
            assert!(p.wants_idle());
        }
    }

    #[test]
    fn astra_startup_waits_for_dictation_if_cooldown_elapsed_while_closed() {
        let mut p = Pool::default();
        assert!(p.configure_astra(Always, true, Some(100), Trigger::AppStart, 200));
        assert!(!p.wants_idle());
        assert!(p.astra_dictation(200));
        p.press(Astra);
        assert!(p.wants_idle());
    }

    #[test]
    fn astra_cooldown_preserves_shared_retention_and_active_work() {
        let mut p = Pool::default();
        p.configure_astra(Always, true, None, Trigger::AppStart, 10);
        p.configure(PostProcess, Always, true);
        p.active.insert(7, Active { reason: reason(Astra), drain: false });
        p.active.insert(8, Active { reason: reason(PostProcess), drain: false });
        p.astra_primary_attempts = 1;
        assert_eq!(p.refill_owner(), Some(PostProcess));

        p.configure_astra(Always, true, Some(100), Trigger::SettingsChange, 20);
        assert!(!p.owner_wants_idle(Astra));
        assert!(p.wants_idle());
        assert!(p.accepts(7, 0) && p.accepts(8, 0));
        assert_eq!(p.refill_owner(), Some(PostProcess));

        p.configure(PostProcess, OnPress, true);
        assert!(!p.wants_idle() && p.refill_owner().is_none());
        assert!(p.active.values().all(|active| !active.drain));
    }

    #[tokio::test(start_paused = true)]
    async fn idle_timeout_starts_on_dictation_and_ends_unless_restarted() {
        let mut p = Pool::default();
        p.configure(Astra, IdleTimeout(Duration::from_secs(60)), true);
        assert!(!p.wants_idle());
        p.signed_out = true;
        p.press(Astra);
        let (old, _) = p.timer(Astra).unwrap();
        p.press(Astra);
        let (new, deadline) = p.timer(Astra).unwrap();
        assert_eq!(deadline, Instant::now() + Duration::from_secs(60));
        assert!(!p.expire(Astra, old));
        assert!(p.wants_idle());
        assert!(p.expire(Astra, new));
        assert!(!p.wants_idle());
    }

    #[test]
    fn mode_changes_invalidate_old_timers_and_cancel_refills() {
        let mut p = Pool::default();
        p.configure(Astra, Always, true);
        p.configure(Astra, IdleTimeout(Duration::from_secs(60)), true);
        let (old, _) = p.timer(Astra).unwrap();
        p.configure(PostProcess, Always, true);
        p.configure(Astra, OnPress, true);
        assert!(!p.expire(Astra, old));
        assert!(p.wants_idle());
        p.configure(PostProcess, Always, false);
        assert!(!p.wants_idle());
        let (refill, _) = Pending::new(1);
        let cancel = refill.cancel.clone();
        p.refill = Some(refill);
        assert!(!p.stop(Some(2)));
        assert!(p.stop(Some(1)));
        drop(p.retire());
        assert!(cancel.is_cancelled());
        p.configure(Astra, Always, true);
        assert!(!p.wants_idle());
        p.press(PostProcess);
        assert!(p.wants_idle());
    }

    #[test]
    fn dropping_a_pending_warmup_cancels_it() {
        let (pending, _) = Pending::<Lease>::new(7);
        let cancel = pending.cancel.clone();
        drop(pending);
        assert!(cancel.is_cancelled());
    }

    #[test]
    fn astra_recheck_recovers_failed_refills_without_undoing_stop_or_text_signout() {
        let mut p = Pool::default();
        p.configure(Astra, Always, true);
        p.signed_out = true;
        p.text_signed_out = true;
        p.refill_failed = true;
        assert!(!p.wants_idle());
        p.auth_restored(Astra);
        assert!(p.wants_idle() && !p.refill_failed && p.text_signed_out);
        assert!(p.stop(None));
        p.auth_restored(Astra);
        assert!(!p.wants_idle());
    }

    #[test]
    fn idle_is_accepted_only_when_keep_alive_wants_one() {
        let mut p = Pool::default();
        p.active.insert(3, Active { reason: reason(Astra), drain: false });
        assert!(!p.accepts(3, 0));
        p.configure(Astra, Always, true);
        assert!(p.accepts(3, 0));
        p.signed_out = true;
        assert!(!p.accepts(3, 0));
        p.press(Astra);
        p.exe_generation += 1;
        assert!(!p.accepts(3, 0));
        let exit = CancellationToken::new();
        p.idle = Some((4, Worker::Fake(exit.clone(), 0)));
        assert!(!p.accepts(3, 1));
        assert!(p.exit(3).is_none());
        exit.cancel();
        assert!(p.exit(4).is_some());
        assert!(p.refill_failed);
        p.shut_down = true;
        p.press(Astra);
        assert!(!p.accepts(3, 1));
        assert!(!p.stop(None));
    }

    #[test]
    fn stale_refill_cannot_replace_or_consume_new_worker() {
        let mut p = Pool::default();
        p.configure(Astra, Always, true);
        let (first, tx) = Pending::new(1);
        p.refill = Some(first);
        assert!(p.stop(Some(1)));
        drop(p.retire());
        assert!(tx.send(Ok(Worker::Fake(CancellationToken::new(), 0))).is_err());
        p.press(Astra);
        let (replacement, tx) = Pending::new(2);
        p.refill = Some(replacement);
        assert!(tx.send(Ok(Worker::Fake(CancellationToken::new(), 0))).is_ok());
        assert!(p.finish_refill(1).is_none());
        drop(p.finish_refill(2));
        assert_eq!(p.idle.as_ref().unwrap().0, 2);
        assert!(!p.refill_failed);
    }

    async fn claim(owner: Owner, prompt: &str) -> Lease {
        acquire(Some(key(owner)), spec(prompt), reason(owner), CancellationToken::new()).await.unwrap()
    }

    // One scenario owns the global registry. Only fake workers may be created.
    #[tokio::test]
    async fn warm_thread_is_used_only_for_the_same_prompt() {
        state(KIND, |p| {
            p.fake = true;
            p.configure(Astra, Always, true);
            p.configure(PostProcess, OnPress, true);
        });
        begin(key(Astra), spec("a"), reason(Astra));
        begin(key(PostProcess), spec("b"), reason(PostProcess));
        let warm = state(KIND, |p| {
            assert_eq!(p.active.len(), 2);
            p.pending[&key(Astra)].1.id
        });
        remove_pending(KIND, key(Astra), Some(warm + 1));
        let a = claim(Astra, "a").await;
        assert_eq!(a.reservation.id, warm);
        let b = claim(PostProcess, "b ").await;
        assert_eq!(b.prepared.spec.instructions, "b ");
        assert!(b.reservation.id > warm + 1);
        let cancel = CancellationToken::new();
        let waiting = acquire(None, spec("wait"), reason(Astra), cancel.clone());
        tokio::pin!(waiting);
        assert!(tokio::time::timeout(Duration::from_millis(5), &mut waiting).await.is_err());
        cancel.cancel();
        assert!(waiting.await.is_err());
        recycle(a).await;
        recycle(b).await;
        let next = claim(PostProcess, "c").await;
        assert_eq!(next.reservation.id, warm);
        assert_eq!(next.prepared.session_id.as_deref(), Some("2"));
        stop_test_worker(warm);
        begin(key(Astra), spec("new"), reason(Astra));
        recycle(next).await;
        assert!(state(KIND, |p| p.idle.is_none()));
        let id = state(KIND, |p| *p.active.keys().next().unwrap());
        stop_test_worker(id);
        let warming = claim(Astra, "new").await;
        assert_eq!(warming.reservation.id, id);
        recycle(warming).await;
        let demand = claim(Astra, "later").await;
        assert!(state(KIND, |p| p.paused_until_press && !p.shut_down));
        drop(demand);
        // An adopted refill is no longer an unassigned process. Stop while
        // unsubscribe is suspended and rearm before the old lease returns.
        let (refill, tx) = Pending::new(100);
        state(KIND, |p| {
            p.press(Astra);
            p.refill = Some(refill);
        });
        begin(key(Astra), spec("adopt"), reason(Astra));
        assert!(tx.send(Ok(Worker::Fake(CancellationToken::new(), 0))).is_ok());
        let adopted = claim(Astra, "adopt").await;
        assert_eq!(adopted.reservation.id, 100);
        let recycling = recycle(adopted);
        tokio::pin!(recycling);
        tokio::select! {
            biased;
            _ = &mut recycling => panic!("expected pending unsubscribe"),
            _ = std::future::ready(()) => {}
        }
        stop_test_worker(100);
        begin(key(PostProcess), spec("other"), reason(PostProcess));
        recycling.await;
        assert!(state(KIND, |p| p.idle.is_none() && !p.paused_until_press));
        let other = claim(PostProcess, "other").await;
        recycle(other).await;
        let deferred = SessionSpec::text(KIND, "default".into(), None, true);
        begin(key(PostProcess), deferred, reason(PostProcess));
        let id = state(KIND, |p| *p.active.keys().next().unwrap());
        let exact = SessionSpec::text(KIND, "default".into(), Some("dynamic".into()), false);
        let other = acquire(Some(key(PostProcess)), exact, reason(PostProcess), CancellationToken::new()).await.unwrap();
        assert_eq!(other.reservation.id, id);
        assert_eq!(other.prepared.spec.instructions, "dynamic");
        assert_eq!(other.prepared.session_id.as_deref(), Some("2"));
        recycle(other).await;
        // Sliding LM claims the recording's warm-up before the final pass.
        let preview = SessionSpec::text(KIND, "default".into(), None, false);
        begin(text_key(42), preview.clone(), reason(PostProcess));
        let first = tokio::time::timeout(Duration::from_secs(1), acquire(
            Some(text_key(42)), preview.clone(), reason(PostProcess), CancellationToken::new(),
        )).await.unwrap().unwrap();
        assert_eq!(first.reservation.id, id);
        recycle(first).await;
        let other = acquire(Some(text_key(42)), preview, reason(PostProcess), CancellationToken::new()).await.unwrap();
        assert_eq!(other.reservation.id, id);
        // A waiter must not wait for the old profile's turn to finish, or
        // turn a profile switch into a retryable protocol error.
        let waiting = acquire(None, spec("stale"), reason(PostProcess), CancellationToken::new());
        tokio::pin!(waiting);
        assert!(tokio::time::timeout(Duration::from_millis(5), &mut waiting).await.is_err());
        invalidate_path(KIND);
        let error = tokio::time::timeout(Duration::from_secs(1), &mut waiting).await.unwrap().err().unwrap();
        assert_eq!(error.downcast_ref::<super::super::codex::TextError>().unwrap().0,
            super::super::catalog::CliError::Cancelled);
        state(KIND, |p| p.shut_down = true);
        recycle(other).await;
        begin(key(Astra), spec("late"), reason(Astra));
        assert!(acquire(None, spec("late"), reason(Astra), CancellationToken::new()).await.is_err());
        state(KIND, |p| {
            assert!(p.active.is_empty() && p.idle.is_none());
            *p = Pool::default();
        });
    }

    #[tokio::test(start_paused = true)]
    async fn longest_recording_keeps_its_warmup_until_processing_deadline() {
        let deadline = Duration::from_secs(
            (MAX_AUDIO_SECS as u64) + BASE_TIMEOUT_SECS,
        );
        assert_eq!(UNCLAIMED_TTL, deadline);

        let task = tokio::spawn(wait_for_unclaimed_expiry(CancellationToken::new()));
        tokio::task::yield_now().await; // the sleep is registered before time moves
        tokio::time::advance(deadline - Duration::from_millis(1)).await;
        tokio::task::yield_now().await;
        assert!(!task.is_finished(), "expired before the deadline");
        tokio::time::advance(Duration::from_millis(1)).await;
        assert!(task.await.unwrap());
    }

    #[tokio::test(start_paused = true)]
    async fn cancelled_warmup_does_not_expire() {
        let cancel = CancellationToken::new();
        let task = tokio::spawn(wait_for_unclaimed_expiry(cancel.clone()));
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(10)).await;
        cancel.cancel();
        assert!(!task.await.unwrap());
    }
}
