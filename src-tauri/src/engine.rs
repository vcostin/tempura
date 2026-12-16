use crate::db::Database;
use crate::models::{AppSettings, Phase, Technique, TechniqueMode, TimerSnapshot, DEFAULT_FLOW_RATIO};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use tauri::{AppHandle, Emitter, Manager};

/// A wall-clock gap this long during focus means the machine slept: focus pauses
/// where it stood and the gap is not counted. Shorter gaps count as usual.
const AWAY_PAUSE: Duration = Duration::from_secs(2 * 60);

/// How often a running focus saves its progress, so a crash loses at most this much.
const SAVE_EVERY: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct EngineHandle {
    inner: Arc<Mutex<Engine>>,
    stop_flag: Arc<AtomicBool>,
}

struct Engine {
    snapshot: TimerSnapshot,
    technique: Option<Technique>,
    settings: AppSettings,
    session_id: Option<String>,
    focus_secs_completed: i64,
    phase_deadline: Option<Instant>,
    phase_started: Option<Instant>,
    paused_remaining: Option<Duration>,
    last_wall: SystemTime,
    last_instant: Instant,
    last_saved: Instant,
    halfway_sent: bool,
    flow_break_secs: i64,
    allow_quit: bool,
}

impl Default for Engine {
    fn default() -> Self {
        Self {
            snapshot: TimerSnapshot::default(),
            technique: None,
            settings: AppSettings::default(),
            session_id: None,
            focus_secs_completed: 0,
            phase_deadline: None,
            phase_started: None,
            paused_remaining: None,
            last_wall: SystemTime::now(),
            last_instant: Instant::now(),
            last_saved: Instant::now(),
            halfway_sent: false,
            flow_break_secs: 0,
            allow_quit: false,
        }
    }
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhaseEvent {
    pub phase: Phase,
    pub previous: Phase,
    pub snapshot: TimerSnapshot,
    pub reason: String,
}

#[derive(Clone, serde::Serialize)]
pub struct HybridBellEvent {
    pub flowing: bool,
}

/// What `tick` does when the running phase reaches zero.
#[derive(Debug, PartialEq)]
enum Expiry {
    /// The Hybrid focus reached its bell. `flowing`: it carried on as Flowtime
    /// by itself (the user opted in); otherwise it waits at zero for a choice.
    HybridBell { flowing: bool },
    Advanced { previous: Phase, next: Phase, hold: bool },
}

/// Notification title and body keys for a phase that ran out.
fn expiry_message_keys(previous: Phase, next: Phase, hold: bool) -> (&'static str, &'static str) {
    let title = match previous {
        Phase::Focus => "notifications.focusComplete",
        Phase::ShortBreak => "notifications.breakComplete",
        Phase::LongBreak => "notifications.longBreakComplete",
        Phase::Idle => "notifications.appName",
    };
    let body = match next {
        Phase::Focus if hold => "notifications.focusReady",
        Phase::ShortBreak if hold => "notifications.shortBreakReady",
        Phase::LongBreak if hold => "notifications.longBreakReady",
        Phase::Focus => "notifications.timeToFocus",
        Phase::ShortBreak => "notifications.enjoyShortBreak",
        Phase::LongBreak => "notifications.earnedLongBreak",
        Phase::Idle => "notifications.sessionFinished",
    };
    (title, body)
}

impl EngineHandle {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Engine::default())),
            stop_flag: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn allow_quit(&self) -> bool {
        self.inner.lock().allow_quit
    }

    pub fn set_allow_quit(&self, allow: bool) {
        self.inner.lock().allow_quit = allow;
    }

    pub fn snapshot(&self) -> TimerSnapshot {
        self.inner.lock().snapshot.clone()
    }

    #[cfg(debug_assertions)]
    pub fn settings(&self) -> AppSettings {
        self.inner.lock().settings.clone()
    }

    pub fn load_settings(&self, settings: AppSettings) {
        let mut eng = self.inner.lock();
        eng.settings = settings.clone();
        eng.snapshot.working_on = settings.working_on;
    }

    pub fn auto_continue(&self) -> bool {
        self.inner.lock().settings.auto_continue
    }

    pub fn mini_timer(&self) -> bool {
        self.inner.lock().settings.mini_timer
    }

    pub fn menu_bar_countdown(&self) -> bool {
        self.inner.lock().settings.menu_bar_countdown
    }

    pub fn portable_self_update(&self) -> bool {
        self.inner.lock().settings.portable_self_update
    }

    pub fn locale(&self) -> String {
        crate::i18n::resolve_locale(&self.inner.lock().settings.locale)
    }

    pub fn start_ticker(self, app: AppHandle) {
        let stop = self.stop_flag.clone();
        thread::Builder::new()
            .name("tempura-timer".into())
            .spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    self.tick(&app);
                    thread::sleep(Duration::from_millis(250));
                }
            })
            .expect("spawn timer thread");
    }

    /// Lock order is engine, then database. May run with the engine locked, so
    /// nothing may take the engine lock while it holds the database.
    fn with_db<T>(app: &AppHandle, f: impl FnOnce(&Database) -> Result<T, crate::db::DbError>) -> Result<T, String> {
        let state = app.state::<crate::AppState>();
        let db = state.db.lock();
        f(&db).map_err(|e| e.to_string())
    }

    pub fn start(&self, app: &AppHandle, technique_id: Option<String>) -> Result<TimerSnapshot, String> {
        let settings = Self::with_db(app, |db| db.get_settings())?;
        let tech_id = technique_id.unwrap_or_else(|| settings.default_technique_id.clone());
        let technique = Self::with_db(app, |db| {
            db.get_technique(&tech_id)?
                .ok_or_else(|| crate::db::DbError::Message("technique not found".into()))
        })?;
        let session_id = Self::with_db(app, |db| db.start_session(&technique, &settings.working_on))?;

        let mut eng = self.inner.lock();
        eng.settings = settings;
        eng.technique = Some(technique.clone());
        eng.session_id = Some(session_id);
        eng.focus_secs_completed = 0;
        eng.snapshot = TimerSnapshot {
            phase: Phase::Idle,
            remaining_secs: 0,
            elapsed_secs: 0,
            duration_secs: 0,
            paused: false,
            running: true,
            cycle: 0,
            technique_id: Some(technique.id.clone()),
            technique_name: Some(technique.name.clone()),
            mode: technique.mode,
            is_flow: technique.mode == TechniqueMode::Flowtime,
            hybrid_switched: false,
            working_on: eng.settings.working_on.clone(),
            awaiting_start: false,
            away_secs: 0,
        };
        eng.halfway_sent = false;
        eng.flow_break_secs = 0;
        eng.paused_remaining = None;

        let previous = Phase::Idle;
        Self::enter_focus(&mut eng);
        let snap = eng.snapshot.clone();
        drop(eng);

        self.emit_phase(app, previous, Phase::Focus, "start");
        self.emit_tick(app);
        self.update_tray(app);
        Ok(snap)
    }

    pub fn pause(&self, app: &AppHandle) -> Result<TimerSnapshot, String> {
        let mut eng = self.inner.lock();
        if !eng.snapshot.running || eng.snapshot.paused || eng.snapshot.phase == Phase::Idle {
            return Ok(eng.snapshot.clone());
        }
        Self::freeze(&mut eng, Instant::now());
        let snap = eng.snapshot.clone();
        drop(eng);
        self.emit_tick(app);
        self.update_tray(app);
        Ok(snap)
    }

    /// Pause the running phase where it stands at `now`. The snapshot is brought up
    /// to `now` too, not left at the last tick: stop() records what it shows.
    fn freeze(eng: &mut Engine, now: Instant) {
        if eng.snapshot.is_flow && eng.snapshot.phase == Phase::Focus {
            // Flowtime: freeze elapsed
            let elapsed = eng
                .phase_started
                .map(|s| now.saturating_duration_since(s))
                .unwrap_or_default();
            eng.snapshot.elapsed_secs = elapsed.as_secs() as i64;
            eng.paused_remaining = Some(elapsed);
        } else {
            let remaining = eng
                .phase_deadline
                .map(|d| d.saturating_duration_since(now))
                .unwrap_or_default();
            eng.snapshot.remaining_secs = remaining.as_secs() as i64;
            if eng.snapshot.duration_secs > 0 {
                eng.snapshot.elapsed_secs = eng.snapshot.duration_secs - eng.snapshot.remaining_secs;
            }
            eng.paused_remaining = Some(remaining);
        }
        eng.phase_deadline = None;
        eng.snapshot.paused = true;
    }

    pub fn resume(&self, app: &AppHandle) -> Result<TimerSnapshot, String> {
        let mut eng = self.inner.lock();
        if !eng.snapshot.running || !eng.snapshot.paused {
            return Ok(eng.snapshot.clone());
        }
        let paused = eng.paused_remaining.take().unwrap_or_default();
        eng.snapshot.paused = false;
        eng.snapshot.awaiting_start = false;
        eng.snapshot.away_secs = 0;
        Self::mark_clocks(&mut eng);

        if eng.snapshot.is_flow && eng.snapshot.phase == Phase::Focus {
            eng.phase_started = Some(Instant::now() - paused);
            eng.phase_deadline = None;
        } else {
            eng.phase_started = Some(Instant::now());
            eng.phase_deadline = Some(Instant::now() + paused);
        }
        let snap = eng.snapshot.clone();
        drop(eng);
        self.emit_tick(app);
        self.update_tray(app);
        Ok(snap)
    }

    /// Resume, except at the Hybrid bell, where resuming means taking the break.
    pub fn resume_or_take_break(&self, app: &AppHandle) -> Result<TimerSnapshot, String> {
        let snap = self.snapshot();
        if snap.running
            && snap.paused
            && snap.mode == TechniqueMode::Hybrid
            && snap.phase == Phase::Focus
            && snap.remaining_secs == 0
            && !snap.hybrid_switched
        {
            return self.skip(app);
        }
        self.resume(app)
    }

    pub fn skip(&self, app: &AppHandle) -> Result<TimerSnapshot, String> {
        let previous;
        {
            let mut eng = self.inner.lock();
            if !eng.snapshot.running {
                return Ok(eng.snapshot.clone());
            }
            previous = eng.snapshot.phase;
            Self::complete_phase(&mut eng, true);
        }
        let phase = self.inner.lock().snapshot.phase;
        self.emit_phase(app, previous, phase, "skip");
        self.persist_progress(app);
        let _ = app.emit("stats-updated", ());
        self.emit_tick(app);
        self.update_tray(app);
        Ok(self.snapshot())
    }

    pub fn reset(&self, app: &AppHandle) -> Result<TimerSnapshot, String> {
        let previous;
        {
            let mut eng = self.inner.lock();
            previous = eng.snapshot.phase;
            if !eng.snapshot.running {
                return Ok(eng.snapshot.clone());
            }
            // Restart current phase
            match eng.snapshot.phase {
                Phase::Focus => Self::restart_focus(&mut eng),
                Phase::ShortBreak => {
                    let secs = eng.technique.as_ref().map(|t| t.short_break_secs).unwrap_or(300);
                    Self::enter_timed_phase(&mut eng, Phase::ShortBreak, secs);
                }
                Phase::LongBreak => {
                    let secs = eng.technique.as_ref().map(|t| t.long_break_secs).unwrap_or(900);
                    Self::enter_timed_phase(&mut eng, Phase::LongBreak, secs);
                }
                Phase::Idle => {}
            }
        }
        // A restarted focus starts from zero: its minute saves no longer count.
        self.persist_progress(app);
        let _ = app.emit("stats-updated", ());
        let phase = self.inner.lock().snapshot.phase;
        self.emit_phase(app, previous, phase, "reset");
        self.emit_tick(app);
        self.update_tray(app);
        Ok(self.snapshot())
    }

    pub fn stop(&self, app: &AppHandle) -> Result<TimerSnapshot, String> {
        let previous;
        let session_id;
        let focus_secs;
        let interrupted;
        let cycles;
        let label;
        {
            let mut eng = self.inner.lock();
            previous = eng.snapshot.phase;
            session_id = eng.session_id.clone();
            (focus_secs, cycles, interrupted) = Self::stop_tally(&eng);
            label = eng.snapshot.working_on.clone();
            eng.snapshot.running = false;
            eng.snapshot.paused = false;
            eng.snapshot.phase = Phase::Idle;
            eng.snapshot.remaining_secs = 0;
            eng.snapshot.elapsed_secs = 0;
            eng.snapshot.duration_secs = 0;
            eng.snapshot.is_flow = false;
            eng.snapshot.hybrid_switched = false;
            eng.snapshot.awaiting_start = false;
            eng.snapshot.away_secs = 0;
            eng.phase_deadline = None;
            eng.phase_started = None;
            eng.paused_remaining = None;
            eng.session_id = None;
            eng.technique = None;
        }
        if let Some(id) = session_id {
            let _ = Self::with_db(app, |db| db.end_session(&id, focus_secs, cycles, interrupted, &label));
        }
        self.emit_phase(app, previous, Phase::Idle, "stop");
        self.emit_tick(app);
        self.update_tray(app);
        let _ = app.emit("stats-updated", ());
        Ok(self.snapshot())
    }

    /// Focus time and cycles to record when the session stops now, and whether
    /// stopping cut a focus short. The focus in progress counts up to where it
    /// stands; stopping in a break, before a held phase starts, or at the Hybrid
    /// bell interrupts nothing. At the bell the focus is done, so its cycle counts.
    fn stop_tally(eng: &Engine) -> (i64, i64, bool) {
        let snap = &eng.snapshot;
        let in_focus = snap.running && snap.phase == Phase::Focus && !snap.awaiting_start;
        if !in_focus {
            return (eng.focus_secs_completed, snap.cycle, false);
        }
        // At the bell, or flowing past it, the fixed focus is done.
        let past_hybrid_bell = snap.mode == TechniqueMode::Hybrid
            && (snap.hybrid_switched || (snap.paused && snap.remaining_secs == 0 && snap.duration_secs > 0));
        let focus = eng.focus_secs_completed + snap.elapsed_secs.max(0);
        if past_hybrid_bell {
            return (focus, snap.cycle + 1, false);
        }
        (focus, snap.cycle, true)
    }

    /// Hybrid: continue past focus bell → switch to flowtime count-up
    pub fn continue_as_flow(&self, app: &AppHandle) -> Result<TimerSnapshot, String> {
        let mut eng = self.inner.lock();
        if eng.snapshot.mode != TechniqueMode::Hybrid || eng.snapshot.phase != Phase::Focus {
            return Err("continue-as-flow only applies during hybrid focus".into());
        }
        if eng.snapshot.hybrid_switched && eng.snapshot.is_flow {
            return Ok(eng.snapshot.clone());
        }
        Self::switch_to_flow(&mut eng);
        let snap = eng.snapshot.clone();
        drop(eng);
        self.emit_tick(app);
        self.update_tray(app);
        Ok(snap)
    }

    /// Turn the Hybrid focus into a Flowtime count-up that carries on from the
    /// time already focused.
    fn switch_to_flow(eng: &mut Engine) {
        eng.snapshot.hybrid_switched = true;
        eng.snapshot.is_flow = true;
        let tech_focus = eng.technique.as_ref().map(|t| t.focus_secs).unwrap_or(25 * 60);
        let already = if eng.snapshot.remaining_secs == 0 {
            tech_focus.max(eng.snapshot.elapsed_secs)
        } else {
            (tech_focus - eng.snapshot.remaining_secs).max(0)
        };
        eng.phase_started = Some(Instant::now() - Duration::from_secs(already as u64));
        eng.phase_deadline = None;
        eng.paused_remaining = None;
        eng.snapshot.paused = false;
        eng.snapshot.awaiting_start = false;
        eng.snapshot.duration_secs = 0;
        eng.snapshot.remaining_secs = 0;
        eng.snapshot.elapsed_secs = already;
        eng.halfway_sent = true;
        Self::mark_clocks(eng);
    }

    /// Count the time away as focus, then carry on.
    pub fn count_away(&self, app: &AppHandle) -> Result<TimerSnapshot, String> {
        let expiry = {
            let mut eng = self.inner.lock();
            if eng.snapshot.away_secs <= 0 {
                return Ok(eng.snapshot.clone());
            }
            Self::credit_away(&mut eng)
        };
        match expiry {
            None => self.resume(app),
            Some(Expiry::HybridBell { flowing }) => {
                self.emit_tick(app);
                let _ = app.emit("hybrid-bell", HybridBellEvent { flowing });
                self.update_tray(app);
                Ok(self.snapshot())
            }
            Some(Expiry::Advanced { previous, next, .. }) => {
                self.emit_phase(app, previous, next, "complete");
                self.persist_progress(app);
                let _ = app.emit("stats-updated", ());
                self.emit_tick(app);
                self.update_tray(app);
                Ok(self.snapshot())
            }
        }
    }

    /// Keep the time away uncounted; the timer stays paused.
    pub fn dismiss_away(&self, app: &AppHandle) -> Result<TimerSnapshot, String> {
        self.inner.lock().snapshot.away_secs = 0;
        self.emit_tick(app);
        self.update_tray(app);
        Ok(self.snapshot())
    }

    fn tick(&self, app: &AppHandle) {
        let mut notifications: Vec<(String, String)> = Vec::new();
        let mut phase_change: Option<(Phase, Phase)> = None;
        let mut emit_halfway = false;
        let mut saved_focus = false;

        {
            let mut eng = self.inner.lock();
            if !eng.snapshot.running || eng.snapshot.paused {
                return;
            }

            if Self::compensate_wall_jump(&mut eng, SystemTime::now(), Instant::now()) {
                drop(eng);
                self.emit_tick(app);
                self.update_tray(app);
                return;
            }

            if eng.snapshot.is_flow && eng.snapshot.phase == Phase::Focus {
                let elapsed = eng
                    .phase_started
                    .map(|s| s.elapsed().as_secs() as i64)
                    .unwrap_or(0);
                eng.snapshot.elapsed_secs = elapsed;
                eng.snapshot.remaining_secs = 0;
                eng.snapshot.duration_secs = 0;
            } else if let Some(deadline) = eng.phase_deadline {
                let remaining = deadline.saturating_duration_since(Instant::now());
                let rem_secs = remaining.as_secs() as i64;
                eng.snapshot.remaining_secs = rem_secs;
                if eng.snapshot.duration_secs > 0 {
                    eng.snapshot.elapsed_secs = eng.snapshot.duration_secs - rem_secs;
                }

                // Halfway tick
                if eng.settings.halfway_tick
                    && !eng.halfway_sent
                    && eng.snapshot.duration_secs > 0
                    && rem_secs <= eng.snapshot.duration_secs / 2
                {
                    eng.halfway_sent = true;
                    emit_halfway = true;
                }

                if rem_secs <= 0 {
                    let loc = crate::i18n::resolve_locale(&eng.settings.locale);
                    match Self::expire_phase(&mut eng) {
                        Expiry::HybridBell { flowing } => {
                            let body = if flowing {
                                "notifications.hybridFlowingBody"
                            } else {
                                "notifications.hybridBody"
                            };
                            notifications.push((
                                crate::i18n::t(&loc, "notifications.focusComplete"),
                                crate::i18n::t(&loc, body),
                            ));
                            drop(eng);
                            self.notify(app, &notifications);
                            self.emit_tick(app);
                            let _ = app.emit("hybrid-bell", HybridBellEvent { flowing });
                            self.update_tray(app);
                            return;
                        }
                        Expiry::Advanced { previous, next, hold } => {
                            phase_change = Some((previous, next));
                            let (title, body) = expiry_message_keys(previous, next, hold);
                            notifications.push((crate::i18n::t(&loc, title), crate::i18n::t(&loc, body)));
                        }
                    }
                }
            }

            if phase_change.is_none() {
                let now = Instant::now();
                if let Some((focus, cycles)) = Self::focus_save_due(&eng, now) {
                    // Written under the engine lock, so a skip or reset can't land
                    // in between and be overwritten by these older numbers.
                    if Self::save_progress(app, &eng, focus, cycles) {
                        eng.last_saved = now;
                        saved_focus = true;
                    }
                }
            }
        }

        if saved_focus {
            let _ = app.emit("stats-updated", ());
        }

        if emit_halfway {
            let loc = self.locale();
            self.notify(
                app,
                &[(
                    crate::i18n::t(&loc, "notifications.halfwayTitle"),
                    crate::i18n::t(&loc, "notifications.halfwayBody"),
                )],
            );
        }

        if let Some((prev, next)) = phase_change {
            self.emit_phase(app, prev, next, "complete");
            self.persist_progress(app);
            self.notify(app, &notifications);
            let _ = app.emit("stats-updated", ());
        }

        self.emit_tick(app);
        // Update tray tooltip ~1/sec
        static LAST_TRAY: AtomicU64 = AtomicU64::new(0);
        let now_secs = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let prev = LAST_TRAY.swap(now_secs, Ordering::Relaxed);
        if now_secs != prev {
            self.update_tray(app);
        }
    }

    /// The running phase hit zero: ring the Hybrid bell, or move to the next phase
    /// (held at its start when auto-continue is off).
    fn expire_phase(eng: &mut Engine) -> Expiry {
        let previous = eng.snapshot.phase;
        // Hybrid: at the focus bell, "keep flowing past the bell" carries the focus
        // on as Flowtime, so ignoring the bell keeps counting. Otherwise pause at zero:
        // "Keep flowing" switches to Flowtime (continue_as_flow); "Take a break"
        // skips to the break.
        if previous == Phase::Focus && eng.snapshot.mode == TechniqueMode::Hybrid && !eng.snapshot.hybrid_switched {
            eng.snapshot.remaining_secs = 0;
            eng.phase_deadline = None;
            if eng.settings.hybrid_keep_flowing {
                Self::switch_to_flow(eng);
                return Expiry::HybridBell { flowing: true };
            }
            eng.snapshot.paused = true;
            return Expiry::HybridBell { flowing: false };
        }
        Self::complete_phase(eng, false);
        let hold = !eng.settings.auto_continue && eng.snapshot.running;
        if hold {
            Self::hold_at_start(eng);
        }
        Expiry::Advanced {
            previous,
            next: eng.snapshot.phase,
            hold,
        }
    }

    /// Auto-continue off: keep the phase that was just entered at its start,
    /// paused, until the user starts it (resume).
    fn hold_at_start(eng: &mut Engine) {
        eng.paused_remaining = Some(if eng.snapshot.is_flow && eng.snapshot.phase == Phase::Focus {
            Duration::ZERO
        } else {
            Duration::from_secs(eng.snapshot.duration_secs.max(0) as u64)
        });
        eng.phase_deadline = None;
        eng.snapshot.paused = true;
        eng.snapshot.awaiting_start = true;
    }

    /// Both clocks as of now, so the next tick measures its gap from here.
    fn mark_clocks(eng: &mut Engine) {
        eng.last_wall = SystemTime::now();
        eng.last_instant = Instant::now();
    }

    /// Detect OS sleep via the wall clock. Returns true when focus was paused
    /// because the machine was away.
    ///
    /// Only the part of the gap that `Instant` missed is taken off the countdown:
    /// `Instant` stops during sleep on some platforms and keeps going on others,
    /// and a stalled tick thread advances both clocks alike.
    fn compensate_wall_jump(eng: &mut Engine, now_wall: SystemTime, now_instant: Instant) -> bool {
        let mut paused = false;
        if let Ok(delta) = now_wall.duration_since(eng.last_wall) {
            let missed = delta.saturating_sub(now_instant.saturating_duration_since(eng.last_instant));
            if delta >= AWAY_PAUSE && eng.snapshot.phase == Phase::Focus {
                Self::pause_for_away(eng, delta);
                paused = true;
            } else if missed > Duration::from_secs(3) {
                if let Some(deadline) = eng.phase_deadline {
                    eng.phase_deadline = Some(deadline.checked_sub(missed).unwrap_or(now_instant));
                }
                if eng.snapshot.is_flow && eng.snapshot.phase == Phase::Focus {
                    if let Some(started) = eng.phase_started {
                        // Count-up: the time Instant missed still passed.
                        eng.phase_started = Some(started.checked_sub(missed).unwrap_or(started));
                    }
                }
            }
        }
        eng.last_wall = now_wall;
        eng.last_instant = now_instant;
        paused
    }

    /// Freeze focus where the last tick left it, before the sleep, whatever
    /// `Instant` did meanwhile (it stops during sleep on some platforms only).
    fn pause_for_away(eng: &mut Engine, gap: Duration) {
        let kept = if eng.snapshot.is_flow {
            eng.snapshot.elapsed_secs
        } else {
            eng.snapshot.remaining_secs
        };
        eng.paused_remaining = Some(Duration::from_secs(kept.max(0) as u64));
        eng.phase_deadline = None;
        eng.snapshot.paused = true;
        eng.snapshot.away_secs = gap.as_secs() as i64;
    }

    /// "Count it as focus": add the away time back. Flowtime grows; a countdown
    /// shrinks and, if the time is used up, its focus ends as finished.
    /// Returns the expiry when the phase ended; otherwise the caller resumes.
    fn credit_away(eng: &mut Engine) -> Option<Expiry> {
        let away = eng.snapshot.away_secs;
        if away <= 0 || !eng.snapshot.paused || eng.snapshot.phase != Phase::Focus {
            return None;
        }
        eng.snapshot.away_secs = 0;
        let kept = eng.paused_remaining.unwrap_or_default();
        let away = Duration::from_secs(away as u64);
        if eng.snapshot.is_flow {
            let elapsed = kept + away;
            eng.paused_remaining = Some(elapsed);
            eng.snapshot.elapsed_secs = elapsed.as_secs() as i64;
            return None;
        }
        let left = kept.saturating_sub(away);
        eng.snapshot.remaining_secs = left.as_secs() as i64;
        eng.snapshot.elapsed_secs = eng.snapshot.duration_secs - eng.snapshot.remaining_secs;
        if !left.is_zero() {
            eng.paused_remaining = Some(left);
            return None;
        }
        eng.paused_remaining = None;
        eng.snapshot.paused = false;
        Some(Self::expire_phase(eng))
    }

    /// Restart the focus from its start. A Hybrid focus that flowed past its bell
    /// starts over as its countdown, not as a count-up from zero.
    fn restart_focus(eng: &mut Engine) {
        if eng.snapshot.mode == TechniqueMode::Hybrid {
            eng.snapshot.hybrid_switched = false;
            eng.snapshot.is_flow = false;
        }
        Self::enter_focus(eng);
    }

    fn enter_focus(eng: &mut Engine) {
        let tech = eng.technique.clone();
        let Some(tech) = tech else { return };

        eng.halfway_sent = false;
        Self::mark_clocks(eng);

        if tech.mode == TechniqueMode::Flowtime || eng.snapshot.hybrid_switched {
            eng.snapshot.phase = Phase::Focus;
            eng.snapshot.is_flow = true;
            eng.snapshot.duration_secs = 0;
            eng.snapshot.remaining_secs = 0;
            eng.snapshot.elapsed_secs = 0;
            eng.phase_started = Some(Instant::now());
            eng.phase_deadline = None;
            eng.snapshot.paused = false;
            eng.snapshot.awaiting_start = false;
            eng.snapshot.away_secs = 0;
            return;
        }

        let secs = tech.focus_secs;
        Self::enter_timed_phase(eng, Phase::Focus, secs);
    }

    fn enter_timed_phase(eng: &mut Engine, phase: Phase, secs: i64) {
        eng.snapshot.phase = phase;
        eng.snapshot.is_flow = false;
        eng.snapshot.duration_secs = secs;
        eng.snapshot.remaining_secs = secs;
        eng.snapshot.elapsed_secs = 0;
        eng.snapshot.paused = false;
        eng.snapshot.awaiting_start = false;
        eng.snapshot.away_secs = 0;
        eng.halfway_sent = false;
        eng.phase_started = Some(Instant::now());
        eng.phase_deadline = Some(Instant::now() + Duration::from_secs(secs.max(0) as u64));
        Self::mark_clocks(eng);
    }

    fn complete_phase(eng: &mut Engine, skipped: bool) {
        let phase = eng.snapshot.phase;
        let tech = eng.technique.clone();
        let Some(tech) = tech else {
            eng.snapshot.phase = Phase::Idle;
            eng.snapshot.running = false;
            return;
        };

        match phase {
            Phase::Focus => {
                let focus_done = if eng.snapshot.is_flow || skipped {
                    eng.snapshot.elapsed_secs
                } else {
                    tech.focus_secs.max(eng.snapshot.elapsed_secs)
                };
                eng.focus_secs_completed += focus_done.max(0);
                eng.snapshot.cycle += 1;

                let ratio = tech
                    .flow_ratio
                    .unwrap_or(DEFAULT_FLOW_RATIO)
                    .clamp(1.0 / 9.0, 1.0 / 3.0);

                if eng.snapshot.is_flow || tech.mode == TechniqueMode::Flowtime || eng.snapshot.hybrid_switched {
                    let break_secs = ((focus_done as f64) * ratio).round() as i64;
                    eng.flow_break_secs = break_secs.max(60);
                    eng.snapshot.hybrid_switched = false;
                    eng.snapshot.is_flow = false;
                    Self::enter_timed_phase(eng, Phase::ShortBreak, eng.flow_break_secs);
                    return;
                }

                let every_n = tech.cycles_before_long.max(1);
                if every_n > 0 && eng.snapshot.cycle % every_n == 0 {
                    Self::enter_timed_phase(eng, Phase::LongBreak, tech.long_break_secs);
                } else {
                    Self::enter_timed_phase(eng, Phase::ShortBreak, tech.short_break_secs);
                }
            }
            Phase::ShortBreak | Phase::LongBreak => {
                // Next focus
                if tech.mode == TechniqueMode::Flowtime {
                    eng.snapshot.is_flow = true;
                    eng.snapshot.hybrid_switched = false;
                }
                Self::enter_focus(eng);
            }
            Phase::Idle => {}
        }
    }

    /// Every `SAVE_EVERY` of a running focus: the focus and cycles to save, counting
    /// the focus so far, so a crash keeps it. A finished phase saves on its own.
    fn focus_save_due(eng: &Engine, now: Instant) -> Option<(i64, i64)> {
        let snap = &eng.snapshot;
        if !snap.running || snap.paused || snap.phase != Phase::Focus {
            return None;
        }
        if now.saturating_duration_since(eng.last_saved) < SAVE_EVERY {
            return None;
        }
        Some((eng.focus_secs_completed + snap.elapsed_secs.max(0), snap.cycle))
    }

    /// Save finished focus and cycles, dropping any running focus saved before.
    fn persist_progress(&self, app: &AppHandle) {
        let mut eng = self.inner.lock();
        let (focus, cycles) = (eng.focus_secs_completed, eng.snapshot.cycle);
        if Self::save_progress(app, &eng, focus, cycles) {
            eng.last_saved = Instant::now();
        }
    }

    /// Takes the engine as locked by the caller: progress writes happen in the
    /// same order as the changes they record. Lock order is engine, then database.
    fn save_progress(app: &AppHandle, eng: &Engine, focus: i64, cycles: i64) -> bool {
        let Some(id) = eng.session_id.as_deref() else {
            return false;
        };
        let label = &eng.snapshot.working_on;
        Self::with_db(app, |db| db.bump_session_progress(id, focus, cycles, label)).is_ok()
    }

    fn emit_tick(&self, app: &AppHandle) {
        let snap = self.snapshot();
        let _ = app.emit("timer-tick", snap);
    }

    fn emit_phase(&self, app: &AppHandle, previous: Phase, phase: Phase, reason: &str) {
        let snapshot = self.snapshot();
        let _ = app.emit(
            "timer-phase",
            PhaseEvent {
                phase,
                previous,
                snapshot,
                reason: reason.into(),
            },
        );
    }

    fn notify(&self, app: &AppHandle, items: &[(String, String)]) {
        let settings = self.inner.lock().settings.clone();
        if !settings.notifications_enabled {
            return;
        }
        let silent = !settings.sound_enabled;
        for (title, body) in items {
            crate::notify::show(app, title, body, silent);
        }
    }

    pub fn update_tray(&self, app: &AppHandle) {
        crate::tray::update_tray_ui(app, &self.snapshot());
    }

    pub fn format_tooltip(snap: &TimerSnapshot, locale: &str) -> String {
        if !snap.running {
            return crate::i18n::t(locale, "tray.tooltipReady");
        }
        let phase = crate::i18n::phase_label(locale, snap.phase.as_str());
        if snap.awaiting_start {
            return crate::i18n::t_vars(locale, "tray.tooltipWaiting", &[("phase", &phase)]);
        }
        if snap.paused {
            return crate::i18n::t_vars(locale, "tray.tooltipPaused", &[("phase", &phase)]);
        }
        if snap.is_flow && snap.phase == Phase::Focus {
            let m = snap.elapsed_secs / 60;
            let s = snap.elapsed_secs % 60;
            let time = format!("{m:02}:{s:02}");
            return crate::i18n::t_vars(
                locale,
                "tray.tooltipRunning",
                &[("phase", &phase), ("time", &time)],
            );
        }
        let m = snap.remaining_secs / 60;
        let s = snap.remaining_secs % 60;
        let time = format!("{m:02}:{s:02}");
        crate::i18n::t_vars(
            locale,
            "tray.tooltipRunning",
            &[("phase", &phase), ("time", &time)],
        )
    }

    /// The text beside the macOS menu bar icon: time left, or time so far in a
    /// flow focus. Nothing while idle or waiting for the user to start a phase.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn menu_bar_title(snap: &TimerSnapshot) -> Option<String> {
        if !snap.running || snap.awaiting_start {
            return None;
        }
        let secs = if snap.is_flow && snap.phase == Phase::Focus {
            snap.elapsed_secs
        } else {
            snap.remaining_secs
        };
        Some(format!("{:02}:{:02}", secs / 60, secs % 60))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::TechniqueKind;

    fn technique(mode: TechniqueMode) -> Technique {
        Technique {
            id: "t".into(),
            name: "Test".into(),
            kind: TechniqueKind::Custom,
            focus_secs: 25 * 60,
            short_break_secs: 5 * 60,
            long_break_secs: 15 * 60,
            cycles_before_long: 4,
            flow_ratio: None,
            accent: None,
            mode,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    /// Engine as `start()` leaves it, without the database and events.
    fn started(tech: Technique) -> Engine {
        let mut eng = Engine::default();
        eng.snapshot.running = true;
        eng.snapshot.mode = tech.mode;
        eng.snapshot.is_flow = tech.mode == TechniqueMode::Flowtime;
        eng.technique = Some(tech);
        EngineHandle::enter_focus(&mut eng);
        eng
    }

    #[test]
    fn classic_focus_is_a_countdown() {
        let eng = started(technique(TechniqueMode::Classic));
        assert_eq!(eng.snapshot.phase, Phase::Focus);
        assert!(!eng.snapshot.is_flow);
        assert_eq!(eng.snapshot.duration_secs, 25 * 60);
        assert_eq!(eng.snapshot.remaining_secs, 25 * 60);
        assert!(eng.phase_deadline.is_some());
    }

    #[test]
    fn finished_focus_credits_full_block_and_enters_short_break() {
        let mut eng = started(technique(TechniqueMode::Classic));
        EngineHandle::complete_phase(&mut eng, false);
        assert_eq!(eng.snapshot.phase, Phase::ShortBreak);
        assert_eq!(eng.snapshot.duration_secs, 5 * 60);
        assert_eq!(eng.snapshot.cycle, 1);
        assert_eq!(eng.focus_secs_completed, 25 * 60);
    }

    #[test]
    fn skipped_focus_credits_only_elapsed() {
        let mut eng = started(technique(TechniqueMode::Classic));
        eng.snapshot.elapsed_secs = 600;
        EngineHandle::complete_phase(&mut eng, true);
        assert_eq!(eng.focus_secs_completed, 600);
        assert_eq!(eng.snapshot.phase, Phase::ShortBreak);
    }

    #[test]
    fn break_returns_to_focus() {
        let mut eng = started(technique(TechniqueMode::Classic));
        EngineHandle::complete_phase(&mut eng, false);
        EngineHandle::complete_phase(&mut eng, false);
        assert_eq!(eng.snapshot.phase, Phase::Focus);
        assert_eq!(eng.snapshot.remaining_secs, 25 * 60);
    }

    #[test]
    fn long_break_every_n_cycles() {
        let mut eng = started(technique(TechniqueMode::Classic));
        let mut breaks = Vec::new();
        for _ in 0..8 {
            EngineHandle::complete_phase(&mut eng, false); // focus -> break
            breaks.push(eng.snapshot.phase);
            EngineHandle::complete_phase(&mut eng, false); // break -> focus
        }
        use Phase::{LongBreak as L, ShortBreak as S};
        assert_eq!(breaks, vec![S, S, S, L, S, S, S, L]);
        assert_eq!(eng.snapshot.cycle, 8);
        assert_eq!(eng.focus_secs_completed, 8 * 25 * 60);
    }

    #[test]
    fn one_cycle_before_long_means_every_break_is_long() {
        let mut tech = technique(TechniqueMode::Classic);
        tech.cycles_before_long = 1;
        let mut eng = started(tech);
        EngineHandle::complete_phase(&mut eng, false);
        assert_eq!(eng.snapshot.phase, Phase::LongBreak);
        assert_eq!(eng.snapshot.duration_secs, 15 * 60);
    }

    #[test]
    fn flowtime_focus_counts_up() {
        let eng = started(technique(TechniqueMode::Flowtime));
        assert_eq!(eng.snapshot.phase, Phase::Focus);
        assert!(eng.snapshot.is_flow);
        assert_eq!(eng.snapshot.duration_secs, 0);
        assert!(eng.phase_deadline.is_none());
        assert!(eng.phase_started.is_some());
    }

    #[test]
    fn flowtime_break_follows_default_ratio() {
        let mut eng = started(technique(TechniqueMode::Flowtime));
        eng.snapshot.elapsed_secs = 50 * 60;
        EngineHandle::complete_phase(&mut eng, false);
        assert_eq!(eng.snapshot.phase, Phase::ShortBreak);
        assert_eq!(eng.snapshot.duration_secs, 10 * 60);
        assert_eq!(eng.focus_secs_completed, 50 * 60);
        assert!(!eng.snapshot.is_flow);
    }

    #[test]
    fn flowtime_ratio_is_clamped() {
        let mut tech = technique(TechniqueMode::Flowtime);
        tech.flow_ratio = Some(0.9);
        let mut eng = started(tech);
        eng.snapshot.elapsed_secs = 60 * 60;
        EngineHandle::complete_phase(&mut eng, false);
        assert_eq!(eng.snapshot.duration_secs, 20 * 60);
    }

    #[test]
    fn flowtime_break_is_at_least_a_minute() {
        let mut eng = started(technique(TechniqueMode::Flowtime));
        eng.snapshot.elapsed_secs = 30;
        EngineHandle::complete_phase(&mut eng, false);
        assert_eq!(eng.snapshot.duration_secs, 60);
    }

    #[test]
    fn flowtime_break_returns_to_count_up_focus() {
        let mut eng = started(technique(TechniqueMode::Flowtime));
        eng.snapshot.elapsed_secs = 25 * 60;
        EngineHandle::complete_phase(&mut eng, false);
        EngineHandle::complete_phase(&mut eng, false);
        assert_eq!(eng.snapshot.phase, Phase::Focus);
        assert!(eng.snapshot.is_flow);
    }

    #[test]
    fn hybrid_switched_focus_takes_a_flow_break_then_resets() {
        let mut eng = started(technique(TechniqueMode::Hybrid));
        assert!(!eng.snapshot.is_flow);
        eng.snapshot.hybrid_switched = true;
        eng.snapshot.is_flow = true;
        eng.snapshot.elapsed_secs = 40 * 60;
        EngineHandle::complete_phase(&mut eng, false);
        assert_eq!(eng.snapshot.phase, Phase::ShortBreak);
        assert_eq!(eng.snapshot.duration_secs, 8 * 60);
        assert!(!eng.snapshot.hybrid_switched);
        EngineHandle::complete_phase(&mut eng, false);
        assert_eq!(eng.snapshot.phase, Phase::Focus);
        assert!(!eng.snapshot.is_flow, "next hybrid focus starts as a countdown");
    }

    #[test]
    fn completing_without_technique_goes_idle() {
        let mut eng = Engine::default();
        eng.snapshot.running = true;
        eng.snapshot.phase = Phase::Focus;
        EngineHandle::complete_phase(&mut eng, false);
        assert_eq!(eng.snapshot.phase, Phase::Idle);
        assert!(!eng.snapshot.running);
    }

    #[test]
    fn hold_keeps_next_break_at_its_start() {
        let mut eng = started(technique(TechniqueMode::Classic));
        EngineHandle::complete_phase(&mut eng, false);
        EngineHandle::hold_at_start(&mut eng);
        assert_eq!(eng.snapshot.phase, Phase::ShortBreak);
        assert!(eng.snapshot.paused && eng.snapshot.awaiting_start);
        assert!(eng.phase_deadline.is_none());
        assert_eq!(eng.paused_remaining, Some(Duration::from_secs(5 * 60)));
        assert_eq!(eng.snapshot.remaining_secs, 5 * 60);
    }

    #[test]
    fn hold_keeps_flowtime_focus_at_zero() {
        let mut eng = started(technique(TechniqueMode::Flowtime));
        eng.snapshot.elapsed_secs = 25 * 60;
        EngineHandle::complete_phase(&mut eng, false);
        EngineHandle::complete_phase(&mut eng, false);
        EngineHandle::hold_at_start(&mut eng);
        assert!(eng.snapshot.is_flow && eng.snapshot.awaiting_start);
        assert_eq!(eng.paused_remaining, Some(Duration::ZERO));
    }

    #[test]
    fn skipping_a_waiting_phase_starts_the_next_one() {
        let mut eng = started(technique(TechniqueMode::Classic));
        EngineHandle::complete_phase(&mut eng, false);
        EngineHandle::hold_at_start(&mut eng);
        EngineHandle::complete_phase(&mut eng, true);
        assert_eq!(eng.snapshot.phase, Phase::Focus);
        assert!(!eng.snapshot.paused && !eng.snapshot.awaiting_start);
        assert!(eng.phase_deadline.is_some());
    }

    #[test]
    fn menu_bar_shows_time_left_while_a_phase_runs() {
        let mut eng = started(technique(TechniqueMode::Classic));
        eng.snapshot.remaining_secs = 24 * 60 + 5;
        assert_eq!(EngineHandle::menu_bar_title(&eng.snapshot).as_deref(), Some("24:05"));
        eng.snapshot.paused = true;
        assert_eq!(EngineHandle::menu_bar_title(&eng.snapshot).as_deref(), Some("24:05"));
    }

    #[test]
    fn menu_bar_counts_up_in_flow_focus() {
        let mut eng = started(technique(TechniqueMode::Flowtime));
        eng.snapshot.elapsed_secs = 61;
        assert_eq!(EngineHandle::menu_bar_title(&eng.snapshot).as_deref(), Some("01:01"));
    }

    #[test]
    fn menu_bar_is_blank_when_idle_or_waiting() {
        let mut eng = started(technique(TechniqueMode::Classic));
        eng.snapshot.awaiting_start = true;
        assert_eq!(EngineHandle::menu_bar_title(&eng.snapshot), None);
        eng.snapshot.running = false;
        assert_eq!(EngineHandle::menu_bar_title(&eng.snapshot), None);
    }

    #[test]
    fn menu_bar_countdown_defaults_on() {
        assert!(AppSettings::default().menu_bar_countdown);
    }

    #[test]
    fn auto_continue_defaults_on() {
        assert!(AppSettings::default().auto_continue);
        assert!(EngineHandle::new().auto_continue());
    }

    #[test]
    fn expiry_with_auto_continue_runs_the_break() {
        let mut eng = started(technique(TechniqueMode::Classic));
        let expiry = EngineHandle::expire_phase(&mut eng);
        assert_eq!(
            expiry,
            Expiry::Advanced { previous: Phase::Focus, next: Phase::ShortBreak, hold: false }
        );
        assert!(!eng.snapshot.paused && !eng.snapshot.awaiting_start);
        assert!(eng.phase_deadline.is_some());
    }

    #[test]
    fn expiry_without_auto_continue_holds_the_break() {
        let mut eng = started(technique(TechniqueMode::Classic));
        eng.settings.auto_continue = false;
        let expiry = EngineHandle::expire_phase(&mut eng);
        assert_eq!(
            expiry,
            Expiry::Advanced { previous: Phase::Focus, next: Phase::ShortBreak, hold: true }
        );
        assert!(eng.snapshot.paused && eng.snapshot.awaiting_start);
        assert_eq!(eng.snapshot.remaining_secs, 5 * 60);
    }

    #[test]
    fn expiry_without_auto_continue_holds_focus_after_a_break() {
        let mut eng = started(technique(TechniqueMode::Classic));
        eng.settings.auto_continue = false;
        EngineHandle::expire_phase(&mut eng);
        // What resume() does to a held phase, minus the clock.
        eng.snapshot.paused = false;
        eng.snapshot.awaiting_start = false;
        let expiry = EngineHandle::expire_phase(&mut eng);
        assert_eq!(
            expiry,
            Expiry::Advanced { previous: Phase::ShortBreak, next: Phase::Focus, hold: true }
        );
        assert_eq!(eng.snapshot.remaining_secs, 25 * 60);
    }

    #[test]
    fn hybrid_bell_waits_at_zero_by_default() {
        let mut eng = started(technique(TechniqueMode::Hybrid));
        assert!(!eng.settings.hybrid_keep_flowing);
        assert_eq!(EngineHandle::expire_phase(&mut eng), Expiry::HybridBell { flowing: false });
        assert_eq!(eng.snapshot.phase, Phase::Focus);
        assert!(eng.snapshot.paused && !eng.snapshot.awaiting_start);
        assert_eq!(eng.snapshot.remaining_secs, 0);
    }

    #[test]
    fn hybrid_bell_keeps_flowing_when_asked_to() {
        let mut eng = started(technique(TechniqueMode::Hybrid));
        eng.settings.hybrid_keep_flowing = true;
        eng.snapshot.elapsed_secs = 25 * 60;
        assert_eq!(EngineHandle::expire_phase(&mut eng), Expiry::HybridBell { flowing: true });
        assert_eq!(eng.snapshot.phase, Phase::Focus);
        assert!(!eng.snapshot.paused);
        assert!(eng.snapshot.is_flow && eng.snapshot.hybrid_switched);
        assert_eq!(eng.snapshot.elapsed_secs, 25 * 60, "the count-up carries on from the bell");
        let started = eng.phase_started.expect("count-up clock");
        assert!(started.elapsed() >= Duration::from_secs(25 * 60 - 1));
    }

    #[test]
    fn flowing_past_the_hybrid_bell_takes_a_break_sized_to_all_the_focus() {
        let mut eng = started(technique(TechniqueMode::Hybrid));
        eng.settings.hybrid_keep_flowing = true;
        EngineHandle::expire_phase(&mut eng);
        eng.snapshot.elapsed_secs = 40 * 60;
        EngineHandle::complete_phase(&mut eng, true);
        assert_eq!(eng.snapshot.phase, Phase::ShortBreak);
        assert_eq!(eng.snapshot.duration_secs, 8 * 60);
        assert_eq!(eng.focus_secs_completed, 40 * 60);
    }

    #[test]
    fn restarting_a_hybrid_focus_past_its_bell_starts_the_countdown_again() {
        let mut eng = started(technique(TechniqueMode::Hybrid));
        eng.settings.hybrid_keep_flowing = true;
        EngineHandle::expire_phase(&mut eng);
        assert!(eng.snapshot.hybrid_switched);
        EngineHandle::restart_focus(&mut eng);
        assert!(!eng.snapshot.hybrid_switched && !eng.snapshot.is_flow);
        assert_eq!(eng.snapshot.remaining_secs, 25 * 60);
        assert_eq!(eng.snapshot.duration_secs, 25 * 60);
    }

    #[test]
    fn stopping_while_flowing_past_the_hybrid_bell_is_a_finished_focus() {
        let mut eng = started(technique(TechniqueMode::Hybrid));
        eng.settings.hybrid_keep_flowing = true;
        EngineHandle::expire_phase(&mut eng);
        eng.snapshot.elapsed_secs = 30 * 60;
        assert_eq!(EngineHandle::stop_tally(&eng), (30 * 60, 1, false));
    }

    #[test]
    fn expiry_messages_say_ready_only_when_held() {
        use Phase::*;
        assert_eq!(
            expiry_message_keys(Focus, ShortBreak, false),
            ("notifications.focusComplete", "notifications.enjoyShortBreak")
        );
        assert_eq!(
            expiry_message_keys(Focus, ShortBreak, true),
            ("notifications.focusComplete", "notifications.shortBreakReady")
        );
        assert_eq!(
            expiry_message_keys(Focus, LongBreak, true),
            ("notifications.focusComplete", "notifications.longBreakReady")
        );
        assert_eq!(
            expiry_message_keys(LongBreak, Focus, true),
            ("notifications.longBreakComplete", "notifications.focusReady")
        );
        // Every key exists in the English catalog.
        for (prev, next, hold) in [(Focus, ShortBreak, true), (ShortBreak, Focus, false)] {
            let (title, body) = expiry_message_keys(prev, next, hold);
            assert_ne!(crate::i18n::t("en", title), title);
            assert_ne!(crate::i18n::t("en", body), body);
        }
    }

    #[test]
    fn gap_the_monotonic_clock_also_saw_is_not_taken_twice() {
        // A stalled tick thread, or a platform whose Instant runs through sleep.
        let mut eng = started(technique(TechniqueMode::Classic));
        EngineHandle::complete_phase(&mut eng, false);
        let deadline = eng.phase_deadline;
        let now = eng.last_wall + Duration::from_secs(60);
        let instant = eng.last_instant + Duration::from_secs(60);
        assert!(!EngineHandle::compensate_wall_jump(&mut eng, now, instant));
        assert_eq!(eng.phase_deadline, deadline);
        assert_eq!(eng.last_instant, instant);
    }

    #[test]
    fn only_the_part_instant_missed_is_compensated() {
        let mut eng = started(technique(TechniqueMode::Classic));
        let deadline = eng.phase_deadline.unwrap();
        let now = eng.last_wall + Duration::from_secs(60);
        let instant = eng.last_instant + Duration::from_secs(20);
        EngineHandle::compensate_wall_jump(&mut eng, now, instant);
        assert_eq!(deadline - eng.phase_deadline.unwrap(), Duration::from_secs(40));
    }

    #[test]
    fn stopping_mid_focus_counts_it_and_is_an_interruption() {
        let mut eng = started(technique(TechniqueMode::Classic));
        EngineHandle::complete_phase(&mut eng, false);
        EngineHandle::complete_phase(&mut eng, false);
        eng.snapshot.elapsed_secs = 24 * 60;
        assert_eq!(EngineHandle::stop_tally(&eng), (25 * 60 + 24 * 60, 1, true));
    }

    #[test]
    fn stopping_mid_flowtime_counts_the_time_so_far() {
        let mut eng = started(technique(TechniqueMode::Flowtime));
        eng.snapshot.elapsed_secs = 300;
        assert_eq!(EngineHandle::stop_tally(&eng), (300, 0, true));
    }

    #[test]
    fn stopping_paused_by_sleep_counts_only_up_to_the_sleep() {
        let mut eng = started(technique(TechniqueMode::Classic));
        eng.snapshot.elapsed_secs = 5 * 60;
        eng.snapshot.remaining_secs = 20 * 60;
        let now = eng.last_wall + Duration::from_secs(42 * 60);
        let still = eng.last_instant; // Instant stopped while asleep
        EngineHandle::compensate_wall_jump(&mut eng, now, still);
        assert_eq!(EngineHandle::stop_tally(&eng), (5 * 60, 0, true));
    }

    #[test]
    fn stopping_after_a_pause_counts_up_to_the_pause() {
        // No tick since the start: the pause itself brings the snapshot up to date.
        let mut eng = started(technique(TechniqueMode::Classic));
        let at = eng.phase_deadline.unwrap() - Duration::from_secs(20 * 60);
        EngineHandle::freeze(&mut eng, at);
        assert_eq!(eng.snapshot.remaining_secs, 20 * 60);
        assert_eq!(eng.paused_remaining, Some(Duration::from_secs(20 * 60)));
        assert_eq!(EngineHandle::stop_tally(&eng), (5 * 60, 0, true));
    }

    #[test]
    fn stopping_a_paused_flowtime_counts_up_to_the_pause() {
        let mut eng = started(technique(TechniqueMode::Flowtime));
        let at = eng.phase_started.unwrap() + Duration::from_secs(7 * 60);
        EngineHandle::freeze(&mut eng, at);
        assert_eq!(eng.paused_remaining, Some(Duration::from_secs(7 * 60)));
        assert_eq!(EngineHandle::stop_tally(&eng), (7 * 60, 0, true));
    }

    #[test]
    fn stopping_in_a_break_is_not_an_interruption() {
        let mut eng = started(technique(TechniqueMode::Classic));
        EngineHandle::complete_phase(&mut eng, false);
        assert_eq!(EngineHandle::stop_tally(&eng), (25 * 60, 1, false));
    }

    #[test]
    fn stopping_before_a_held_focus_starts_is_not_an_interruption() {
        let mut eng = started(technique(TechniqueMode::Classic));
        eng.settings.auto_continue = false;
        EngineHandle::complete_phase(&mut eng, false);
        EngineHandle::expire_phase(&mut eng);
        assert_eq!(eng.snapshot.phase, Phase::Focus);
        assert!(eng.snapshot.awaiting_start);
        assert_eq!(EngineHandle::stop_tally(&eng), (25 * 60, 1, false));
    }

    #[test]
    fn stopping_at_the_hybrid_bell_keeps_the_whole_focus_and_its_cycle() {
        let mut eng = started(technique(TechniqueMode::Hybrid));
        eng.snapshot.remaining_secs = 0;
        eng.snapshot.elapsed_secs = 25 * 60;
        assert_eq!(EngineHandle::expire_phase(&mut eng), Expiry::HybridBell { flowing: false });
        assert_eq!(EngineHandle::stop_tally(&eng), (25 * 60, 1, false));
    }

    #[test]
    fn running_focus_saves_its_progress_every_minute() {
        let mut eng = started(technique(TechniqueMode::Classic));
        let t0 = eng.last_saved;
        eng.snapshot.elapsed_secs = 59;
        assert_eq!(EngineHandle::focus_save_due(&eng, t0 + Duration::from_secs(59)), None);
        eng.snapshot.elapsed_secs = 60;
        assert_eq!(EngineHandle::focus_save_due(&eng, t0 + SAVE_EVERY), Some((60, 0)));
        // Still due until a save succeeds and moves the clock.
        assert_eq!(EngineHandle::focus_save_due(&eng, t0 + SAVE_EVERY + Duration::from_secs(1)), Some((60, 0)));
        eng.last_saved = t0 + SAVE_EVERY;
        assert_eq!(EngineHandle::focus_save_due(&eng, t0 + SAVE_EVERY + Duration::from_secs(30)), None);
    }

    #[test]
    fn saved_progress_adds_the_focus_so_far_to_finished_ones() {
        let mut eng = started(technique(TechniqueMode::Flowtime));
        EngineHandle::complete_phase(&mut eng, false);
        EngineHandle::complete_phase(&mut eng, false);
        eng.focus_secs_completed = 40 * 60;
        eng.snapshot.elapsed_secs = 12 * 60;
        let later = eng.last_saved + SAVE_EVERY;
        assert_eq!(EngineHandle::focus_save_due(&eng, later), Some((52 * 60, 1)));
    }

    #[test]
    fn breaks_and_pauses_do_not_save_on_the_clock() {
        let mut eng = started(technique(TechniqueMode::Classic));
        let later = eng.last_saved + SAVE_EVERY;
        eng.snapshot.paused = true;
        assert_eq!(EngineHandle::focus_save_due(&eng, later), None);
        eng.snapshot.paused = false;
        EngineHandle::complete_phase(&mut eng, false);
        assert_eq!(eng.snapshot.phase, Phase::ShortBreak);
        assert_eq!(EngineHandle::focus_save_due(&eng, later), None);
    }

    #[test]
    fn small_wall_gap_is_ignored() {
        let mut eng = started(technique(TechniqueMode::Classic));
        let deadline = eng.phase_deadline;
        let now = eng.last_wall + Duration::from_secs(2);
        let still = eng.last_instant; // Instant stopped while asleep
        EngineHandle::compensate_wall_jump(&mut eng, now, still);
        assert_eq!(eng.phase_deadline, deadline);
        assert_eq!(eng.last_wall, now);
    }

    #[test]
    fn short_focus_gap_pulls_deadline_forward() {
        let mut eng = started(technique(TechniqueMode::Classic));
        let deadline = eng.phase_deadline.unwrap();
        let now = eng.last_wall + Duration::from_secs(60);
        let still = eng.last_instant; // Instant stopped while asleep
        assert!(!EngineHandle::compensate_wall_jump(&mut eng, now, still));
        let moved = deadline - eng.phase_deadline.unwrap();
        assert_eq!(moved, Duration::from_secs(60));
    }

    #[test]
    fn sleep_during_a_break_lets_the_break_run() {
        let mut eng = started(technique(TechniqueMode::Classic));
        EngineHandle::complete_phase(&mut eng, false);
        assert_eq!(eng.snapshot.phase, Phase::ShortBreak);
        let deadline = eng.phase_deadline.unwrap();
        let now = eng.last_wall + Duration::from_secs(600);
        let still = eng.last_instant; // Instant stopped while asleep
        assert!(!EngineHandle::compensate_wall_jump(&mut eng, now, still));
        assert!(!eng.snapshot.paused);
        assert_eq!(eng.snapshot.away_secs, 0);
        assert_eq!(deadline - eng.phase_deadline.unwrap(), Duration::from_secs(600));
    }

    #[test]
    fn sleep_during_countdown_focus_pauses_where_it_stood() {
        let mut eng = started(technique(TechniqueMode::Classic));
        eng.snapshot.remaining_secs = 20 * 60;
        let now = eng.last_wall + Duration::from_secs(42 * 60);
        let still = eng.last_instant; // Instant stopped while asleep
        assert!(EngineHandle::compensate_wall_jump(&mut eng, now, still));
        assert!(eng.snapshot.paused);
        assert_eq!(eng.phase_deadline, None);
        assert_eq!(eng.paused_remaining, Some(Duration::from_secs(20 * 60)));
        assert_eq!(eng.snapshot.away_secs, 42 * 60);
        assert_eq!(eng.last_wall, now);
    }

    #[test]
    fn sleep_during_flowtime_is_not_counted() {
        let mut eng = started(technique(TechniqueMode::Flowtime));
        eng.snapshot.elapsed_secs = 300;
        let now = eng.last_wall + Duration::from_secs(2 * 60);
        let still = eng.last_instant; // Instant stopped while asleep
        assert!(EngineHandle::compensate_wall_jump(&mut eng, now, still));
        assert!(eng.snapshot.paused);
        assert_eq!(eng.paused_remaining, Some(Duration::from_secs(300)));
        assert_eq!(eng.snapshot.away_secs, 120);
    }

    #[test]
    fn counting_away_time_grows_flowtime() {
        let mut eng = started(technique(TechniqueMode::Flowtime));
        eng.snapshot.elapsed_secs = 300;
        let now = eng.last_wall + Duration::from_secs(600);
        let still = eng.last_instant; // Instant stopped while asleep
        EngineHandle::compensate_wall_jump(&mut eng, now, still);
        assert_eq!(EngineHandle::credit_away(&mut eng), None);
        assert_eq!(eng.paused_remaining, Some(Duration::from_secs(900)));
        assert_eq!(eng.snapshot.elapsed_secs, 900);
        assert_eq!(eng.snapshot.away_secs, 0);
    }

    #[test]
    fn counting_away_time_shrinks_a_countdown() {
        let mut eng = started(technique(TechniqueMode::Classic));
        eng.snapshot.remaining_secs = 20 * 60;
        let now = eng.last_wall + Duration::from_secs(15 * 60);
        let still = eng.last_instant; // Instant stopped while asleep
        EngineHandle::compensate_wall_jump(&mut eng, now, still);
        assert_eq!(EngineHandle::credit_away(&mut eng), None);
        assert_eq!(eng.paused_remaining, Some(Duration::from_secs(5 * 60)));
        assert_eq!(eng.snapshot.remaining_secs, 5 * 60);
        assert!(eng.snapshot.paused);
    }

    #[test]
    fn counting_away_time_past_the_end_finishes_focus() {
        let mut eng = started(technique(TechniqueMode::Classic));
        eng.snapshot.remaining_secs = 10 * 60;
        let now = eng.last_wall + Duration::from_secs(42 * 60);
        let still = eng.last_instant; // Instant stopped while asleep
        EngineHandle::compensate_wall_jump(&mut eng, now, still);
        let expiry = EngineHandle::credit_away(&mut eng);
        assert!(
            matches!(expiry, Some(Expiry::Advanced { previous: Phase::Focus, next: Phase::ShortBreak, .. })),
            "{expiry:?}"
        );
        assert_eq!(eng.focus_secs_completed, 25 * 60);
    }

    #[test]
    fn nothing_to_count_without_an_away_gap() {
        let mut eng = started(technique(TechniqueMode::Classic));
        eng.snapshot.paused = true;
        assert_eq!(EngineHandle::credit_away(&mut eng), None);
        assert_eq!(eng.snapshot.away_secs, 0);
    }

    #[test]
    fn resuming_clears_the_away_gap() {
        let mut eng = started(technique(TechniqueMode::Classic));
        let now = eng.last_wall + Duration::from_secs(600);
        let still = eng.last_instant; // Instant stopped while asleep
        EngineHandle::compensate_wall_jump(&mut eng, now, still);
        EngineHandle::enter_focus(&mut eng);
        assert_eq!(eng.snapshot.away_secs, 0);
    }

    #[test]
    fn tooltip_formats_each_state() {
        let mut snap = TimerSnapshot::default();
        assert_eq!(EngineHandle::format_tooltip(&snap, "en"), "Tempura · Ready");

        snap.running = true;
        snap.phase = Phase::Focus;
        snap.remaining_secs = 24 * 60 + 5;
        let running = EngineHandle::format_tooltip(&snap, "en");
        assert!(running.ends_with("· 24:05"), "{running}");

        snap.is_flow = true;
        snap.elapsed_secs = 61;
        let flow = EngineHandle::format_tooltip(&snap, "en");
        assert!(flow.ends_with("· 01:01"), "{flow}");

        snap.paused = true;
        let paused = EngineHandle::format_tooltip(&snap, "en");
        assert!(paused.ends_with("· Paused"), "{paused}");

        snap.awaiting_start = true;
        let waiting = EngineHandle::format_tooltip(&snap, "en");
        assert!(waiting.ends_with("· Ready"), "{waiting}");
    }
}
