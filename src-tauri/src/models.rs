use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Idle,
    Focus,
    ShortBreak,
    LongBreak,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Idle => "idle",
            Phase::Focus => "focus",
            Phase::ShortBreak => "short_break",
            Phase::LongBreak => "long_break",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TechniqueKind {
    System,
    Custom,
}

/// How a technique runs its focus: a countdown, a count-up (Flowtime), or a
/// countdown whose bell offers to keep flowing (Hybrid).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TechniqueMode {
    #[default]
    Classic,
    Flowtime,
    Hybrid,
}

impl TechniqueMode {
    pub fn as_str(self) -> &'static str {
        match self {
            TechniqueMode::Classic => "classic",
            TechniqueMode::Flowtime => "flowtime",
            TechniqueMode::Hybrid => "hybrid",
        }
    }

    /// The stored name; anything else reads as Classic, so one odd row can't
    /// keep the techniques list from loading.
    pub fn from_stored(value: &str) -> Self {
        match value {
            "flowtime" => TechniqueMode::Flowtime,
            "hybrid" => TechniqueMode::Hybrid,
            _ => TechniqueMode::Classic,
        }
    }
}

impl rusqlite::ToSql for TechniqueMode {
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        Ok(self.as_str().into())
    }
}

impl rusqlite::types::FromSql for TechniqueMode {
    fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        value.as_str().map(TechniqueMode::from_stored)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Technique {
    pub id: String,
    pub name: String,
    pub kind: TechniqueKind,
    pub focus_secs: i64,
    pub short_break_secs: i64,
    pub long_break_secs: i64,
    pub cycles_before_long: i64,
    pub flow_ratio: Option<f64>,
    pub accent: Option<String>,
    pub mode: TechniqueMode,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TechniqueInput {
    pub name: String,
    pub focus_secs: i64,
    pub short_break_secs: i64,
    pub long_break_secs: i64,
    pub cycles_before_long: i64,
    pub flow_ratio: Option<f64>,
    pub accent: Option<String>,
    /// Classic when not given.
    pub mode: Option<TechniqueMode>,
}

/// Saved as one JSON row (see `db.rs`). A setting missing from the saved copy,
/// say one added in a later version, takes its value from `Default`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub theme: String,
    pub notifications_enabled: bool,
    pub sound_enabled: bool,
    pub halfway_tick: bool,
    pub default_technique_id: String,
    pub start_minimized: bool,
    pub working_on: String,
    pub locale: String,
    /// Quiet GitHub Releases check when the app starts. Default on.
    pub check_updates_on_launch: bool,
    /// Techniques left off the timer's picker. Empty: everything shows.
    pub hidden_technique_ids: Vec<String>,
    /// Start the next break or focus on its own. Off: wait for the user.
    pub auto_continue: bool,
    /// Opt-in system-wide shortcuts. Empty: none registered.
    pub global_hotkeys: GlobalHotkeys,
    /// macOS: the time left shows next to the menu bar icon. Default on.
    pub menu_bar_countdown: bool,
    /// Windows portable copy: "Update & restart" replaces its own exe. Default off:
    /// it only says a new version is out.
    pub portable_self_update: bool,
    /// Hybrid: at the bell, carry on as Flowtime instead of pausing for a
    /// choice. Default off.
    pub hybrid_keep_flowing: bool,
    /// A small always-on-top window with the ring and the clock. Default off.
    pub mini_timer: bool,
}

/// Recorded system-wide shortcuts, like "Control+Alt+KeyP"; empty means not set.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GlobalHotkeys {
    pub toggle: String,
    pub skip: String,
    pub show: String,
    /// Wayland: the user set shortcuts up through the desktop's portal.
    pub portal: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: "batter".into(),
            notifications_enabled: true,
            sound_enabled: true,
            halfway_tick: false,
            default_technique_id: "classic".into(),
            start_minimized: false,
            working_on: String::new(),
            locale: String::new(),
            check_updates_on_launch: true,
            hidden_technique_ids: Vec::new(),
            auto_continue: true,
            global_hotkeys: GlobalHotkeys::default(),
            menu_bar_countdown: true,
            portable_self_update: false,
            hybrid_keep_flowing: false,
            mini_timer: false,
        }
    }
}

pub const THEME_IDS: &[&str] = &["batter", "mist", "grove", "dusk", "sandstone"];
const NAME_MAX: usize = 80;
const ID_MAX: usize = 64;
const WORKING_ON_MAX: usize = 200;
const LOCALE_MAX: usize = 16;
const HIDDEN_MAX: usize = 256;
const ACCENT_MAX: usize = 16;
const SECS_MAX: i64 = 8 * 60 * 60;
const CYCLES_MIN: i64 = 1;
const CYCLES_MAX: i64 = 12;
const FLOW_RATIO_MIN: f64 = 1.0 / 9.0;
const FLOW_RATIO_MAX: f64 = 1.0 / 3.0;
/// Break ≈ work × this when a technique has no `flow_ratio` of its own.
pub const DEFAULT_FLOW_RATIO: f64 = 0.2;

pub fn validate_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > ID_MAX {
        return Err("invalid id".into());
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("invalid id".into());
    }
    Ok(())
}

fn reject_control(s: &str, label: &str) -> Result<(), String> {
    if s.chars().any(|c| c.is_control()) {
        return Err(format!("{label} contains control characters"));
    }
    Ok(())
}

fn clamp_flow_ratio(ratio: f64) -> Result<f64, String> {
    if !ratio.is_finite() {
        return Err("flow ratio must be a finite number".into());
    }
    if !(FLOW_RATIO_MIN..=FLOW_RATIO_MAX).contains(&ratio) {
        return Err("flow ratio must be between 1/9 and 1/3".into());
    }
    Ok(ratio)
}

fn validate_secs(value: i64, label: &str, allow_zero: bool) -> Result<i64, String> {
    let min = if allow_zero { 0 } else { 1 };
    if value < min || value > SECS_MAX {
        return Err(format!(
            "{label} must be between {min} and {SECS_MAX} seconds"
        ));
    }
    Ok(value)
}

impl TechniqueInput {
    pub fn validated(mut self) -> Result<Self, String> {
        self.name = self.name.trim().to_string();
        if self.name.is_empty() {
            self.name = "Custom".into();
        }
        if self.name.chars().count() > NAME_MAX {
            return Err(format!("name must be at most {NAME_MAX} characters"));
        }
        reject_control(&self.name, "name")?;

        // An unknown mode never gets this far: it fails to deserialize.
        let mode = self.mode.unwrap_or_default();
        let allow_zero = mode == TechniqueMode::Flowtime;
        self.mode = Some(mode);

        self.focus_secs = validate_secs(self.focus_secs, "focus", allow_zero)?;
        self.short_break_secs = validate_secs(self.short_break_secs, "short break", true)?;
        self.long_break_secs = validate_secs(self.long_break_secs, "long break", true)?;

        if self.cycles_before_long < CYCLES_MIN || self.cycles_before_long > CYCLES_MAX {
            return Err(format!(
                "cycles before long break must be {CYCLES_MIN}–{CYCLES_MAX}"
            ));
        }

        if let Some(ratio) = self.flow_ratio {
            self.flow_ratio = Some(clamp_flow_ratio(ratio)?);
        }

        if let Some(accent) = self.accent.take() {
            let accent = accent.trim().to_string();
            if accent.is_empty() {
                self.accent = None;
            } else {
                if accent.len() > ACCENT_MAX {
                    return Err("accent is too long".into());
                }
                if !accent.chars().all(|c| c.is_ascii_hexdigit() || c == '#') {
                    return Err("accent must be a hex color".into());
                }
                self.accent = Some(accent);
            }
        }

        Ok(self)
    }
}

impl AppSettings {
    pub fn validated(mut self) -> Result<Self, String> {
        self.theme = self.theme.trim().to_ascii_lowercase();
        if !THEME_IDS.contains(&self.theme.as_str()) {
            return Err("unknown theme".into());
        }

        self.default_technique_id = self.default_technique_id.trim().to_string();
        validate_id(&self.default_technique_id)?;

        self.working_on = self
            .working_on
            .chars()
            .filter(|c| *c == ' ' || *c == '\t' || !c.is_control())
            .take(WORKING_ON_MAX)
            .collect();

        self.locale = self.locale.trim().to_string();
        if !self.locale.is_empty()
            && (self.locale.len() > LOCALE_MAX
                || !self
                    .locale
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-'))
        {
            return Err("invalid locale".into());
        }

        let mut hidden: Vec<String> = Vec::new();
        for id in &self.hidden_technique_ids {
            let id = id.trim();
            validate_id(id)?;
            // The default technique is what the timer opens on, so it stays visible.
            if id != self.default_technique_id && !hidden.iter().any(|h| h == id) {
                hidden.push(id.to_string());
            }
        }
        if hidden.len() > HIDDEN_MAX {
            return Err("too many hidden techniques".into());
        }
        self.hidden_technique_ids = hidden;

        let hotkeys = &mut self.global_hotkeys;
        for value in [&mut hotkeys.toggle, &mut hotkeys.skip, &mut hotkeys.show] {
            *value = crate::hotkeys::usable(value.trim().to_string());
            if !value.is_empty() && crate::hotkeys::check(value).is_err() {
                return Err("invalid global shortcut".into());
            }
        }
        let set: Vec<&String> = [&hotkeys.toggle, &hotkeys.skip, &hotkeys.show]
            .into_iter()
            .filter(|v| !v.is_empty())
            .collect();
        if set.iter().enumerate().any(|(i, v)| set[..i].contains(v)) {
            return Err("the same global shortcut is set twice".into());
        }

        Ok(self)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimerSnapshot {
    pub phase: Phase,
    pub remaining_secs: i64,
    pub elapsed_secs: i64,
    pub duration_secs: i64,
    pub paused: bool,
    pub running: bool,
    pub cycle: i64,
    pub technique_id: Option<String>,
    pub technique_name: Option<String>,
    pub mode: TechniqueMode,
    pub is_flow: bool,
    pub hybrid_switched: bool,
    pub working_on: String,
    /// The next phase is set up but waits for the user (auto-continue off).
    pub awaiting_start: bool,
    /// Seconds the machine was away (asleep) when focus was paused for it; 0 otherwise.
    pub away_secs: i64,
}

impl Default for TimerSnapshot {
    fn default() -> Self {
        Self {
            phase: Phase::Idle,
            remaining_secs: 0,
            elapsed_secs: 0,
            duration_secs: 0,
            paused: false,
            running: false,
            cycle: 0,
            technique_id: None,
            technique_name: None,
            mode: TechniqueMode::Classic,
            is_flow: false,
            hybrid_switched: false,
            working_on: String::new(),
            awaiting_start: false,
            away_secs: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DayStats {
    pub focus_secs_today: i64,
    pub completed_cycles_today: i64,
    pub sessions_today: i64,
    pub streak_days: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DayBucket {
    /// Local calendar date `YYYY-MM-DD`.
    pub date: String,
    pub focus_secs: i64,
    pub completed_cycles: i64,
    pub sessions: i64,
}

/// Stats for any span of local days, for the stats screen and the report.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeriodStats {
    /// First local day, `YYYY-MM-DD`, inclusive.
    pub from: String,
    /// Last local day, `YYYY-MM-DD`, inclusive.
    pub to: String,
    pub focus_secs: i64,
    pub completed_cycles: i64,
    /// Sessions active in the period or started in it, each counted once.
    pub sessions: i64,
    /// Days with any focus.
    pub active_days: i64,
    /// Most consecutive days with focus inside the period.
    pub longest_streak: i64,
    /// One bucket per day, oldest first, empty days included.
    pub buckets: Vec<DayBucket>,
    pub by_label: Vec<FocusShare>,
    pub by_technique: Vec<FocusShare>,
    /// Focus and cycles per weekday and local hour; only cells with any.
    pub hours: Vec<HourCell>,
    /// How many of each weekday the period holds (Monday first), to average `hours` per week.
    pub weekday_counts: [i64; 7],
    /// Per technique: focus, sessions and how many ended without being cut
    /// short, largest focus first.
    pub techniques: Vec<TechniqueUsage>,
    /// Totals of the period it is compared with.
    pub previous: PeriodTotals,
    /// The first day with any focus or cycle ever, for an "all time" view.
    pub first_day: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HourCell {
    /// 0 = Monday … 6 = Sunday.
    pub weekday: u8,
    /// Local hour, 0–23.
    pub hour: u8,
    pub focus_secs: i64,
    pub cycles: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TechniqueUsage {
    /// None once a custom technique is deleted; rows then group by name.
    pub technique_id: Option<String>,
    /// The name it had (most recent spelling); built-ins are named by id in the UI.
    pub name: String,
    /// None once the technique is deleted.
    pub mode: Option<TechniqueMode>,
    pub focus_secs: i64,
    /// Sessions with focus or cycles in the period.
    pub sessions: i64,
    /// Of `ended`, those not stopped in the middle of a focus block or cut off
    /// by a crash. Only meaningful for fixed intervals: Flowtime ends mid-focus.
    pub finished: i64,
    /// Sessions that have ended (a running one doesn't count yet).
    pub ended: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeriodTotals {
    pub from: String,
    pub to: String,
    pub focus_secs: i64,
    pub completed_cycles: i64,
    pub sessions: i64,
    pub active_days: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareKind {
    /// A label or technique.
    Named,
    /// Everything past the top rows, folded together.
    Other,
    /// Sessions with no label.
    None,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusShare {
    /// The label or technique name; empty for "other" and "none".
    pub name: String,
    /// The technique's id on by-technique rows, so the UI can name built-ins
    /// in the user's language.
    pub technique_id: Option<String>,
    pub focus_secs: i64,
    pub kind: ShareKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    pub privacy: String,
    /// True for `tauri:dev` / debug builds — gates developer-only UI.
    pub debug: bool,
    /// Which desktop notification backend is active (Debug page).
    pub notification_backend: String,
    /// The Windows portable exe (built with the `portable` feature).
    pub portable: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classic_input() -> TechniqueInput {
        TechniqueInput {
            name: "Deep work".into(),
            focus_secs: 25 * 60,
            short_break_secs: 5 * 60,
            long_break_secs: 15 * 60,
            cycles_before_long: 4,
            flow_ratio: None,
            accent: Some("#6B8F71".into()),
            mode: Some(TechniqueMode::Classic),
        }
    }

    #[test]
    fn technique_accepts_normal_custom() {
        let v = classic_input().validated().unwrap();
        assert_eq!(v.name, "Deep work");
        assert_eq!(v.mode, Some(TechniqueMode::Classic));
    }

    #[test]
    fn technique_rejects_huge_focus() {
        let mut input = classic_input();
        input.focus_secs = 99 * 60 * 60;
        assert!(input.validated().is_err());
    }

    #[test]
    fn technique_rejects_unknown_mode() {
        let mut json = serde_json::to_value(classic_input()).unwrap();
        json["mode"] = "shell".into();
        assert!(serde_json::from_value::<TechniqueInput>(json).is_err());
    }

    #[test]
    fn technique_mode_is_classic_when_not_given() {
        let mut input = classic_input();
        input.mode = None;
        assert_eq!(input.validated().unwrap().mode, Some(TechniqueMode::Classic));
    }

    #[test]
    fn technique_modes_keep_their_wire_names() {
        for (mode, name) in [
            (TechniqueMode::Classic, "classic"),
            (TechniqueMode::Flowtime, "flowtime"),
            (TechniqueMode::Hybrid, "hybrid"),
        ] {
            assert_eq!(serde_json::to_value(mode).unwrap(), name);
            assert_eq!(mode.as_str(), name);
            assert_eq!(TechniqueMode::from_stored(name), mode);
        }
        assert_eq!(TechniqueMode::from_stored("odd"), TechniqueMode::Classic);
    }

    #[test]
    fn flowtime_allows_zero_focus() {
        let input = TechniqueInput {
            name: "Flow".into(),
            focus_secs: 0,
            short_break_secs: 0,
            long_break_secs: 0,
            cycles_before_long: 1,
            flow_ratio: Some(DEFAULT_FLOW_RATIO),
            accent: None,
            mode: Some(TechniqueMode::Flowtime),
        };
        assert!(input.validated().is_ok());
    }

    #[test]
    fn settings_rejects_unknown_theme() {
        let s = AppSettings {
            theme: "not-a-theme".into(),
            ..Default::default()
        };
        assert!(s.validated().is_err());
    }

    #[test]
    fn settings_truncates_working_on() {
        let s = AppSettings {
            working_on: "x".repeat(500),
            ..Default::default()
        };
        let v = s.validated().unwrap();
        assert_eq!(v.working_on.chars().count(), 200);
    }

    #[test]
    fn settings_default_checks_updates_on_launch() {
        assert!(AppSettings::default().check_updates_on_launch);
    }

    #[test]
    fn settings_hidden_ids_are_deduped_and_keep_default_visible() {
        let s = AppSettings {
            hidden_technique_ids: vec!["deep".into(), " deep ".into(), "classic".into()],
            ..Default::default()
        };
        let v = s.validated().unwrap();
        assert_eq!(v.hidden_technique_ids, vec!["deep".to_string()]);
    }

    fn with_hotkeys(toggle: &str, skip: &str, show: &str) -> AppSettings {
        AppSettings {
            global_hotkeys: GlobalHotkeys { toggle: toggle.into(), skip: skip.into(), show: show.into(), portal: false },
            ..Default::default()
        }
    }

    #[test]
    fn settings_have_no_global_hotkeys_by_default() {
        assert_eq!(AppSettings::default().global_hotkeys, GlobalHotkeys::default());
    }

    #[test]
    fn settings_trim_and_keep_valid_global_hotkeys() {
        let v = with_hotkeys(" Control+Alt+KeyP ", "", "").validated().unwrap();
        assert_eq!(v.global_hotkeys.toggle, "Control+Alt+KeyP");
    }

    #[test]
    fn settings_reject_typing_keys_and_duplicate_hotkeys() {
        assert!(with_hotkeys("KeyP", "", "").validated().is_err());
        assert!(with_hotkeys("Control+Alt+KeyP", "Control+Alt+KeyP", "").validated().is_err());
    }

    #[test]
    fn settings_clear_reserved_hotkeys_instead_of_failing() {
        // Saved before they were refused: other settings must still save.
        let v = with_hotkeys("Control+KeyC", "Control+Alt+KeyS", "").validated().unwrap();
        assert_eq!(v.global_hotkeys.toggle, "");
        assert_eq!(v.global_hotkeys.skip, "Control+Alt+KeyS");
    }

    #[test]
    fn settings_hidden_ids_reject_bad_id() {
        let s = AppSettings {
            hidden_technique_ids: vec!["a,b".into()],
            ..Default::default()
        };
        assert!(s.validated().is_err());
    }

    #[test]
    fn settings_hidden_ids_default_when_missing() {
        let mut json = serde_json::to_value(AppSettings::default()).unwrap();
        json.as_object_mut().unwrap().remove("hiddenTechniqueIds");
        let s: AppSettings = serde_json::from_value(json).unwrap();
        assert!(s.hidden_technique_ids.is_empty());
    }

    #[test]
    fn settings_json_omits_global_rhythm() {
        let json = serde_json::to_value(AppSettings::default()).unwrap();
        assert!(json.get("flowRatio").is_none());
        assert!(json.get("longBreakEveryN").is_none());
        assert!(json.get("flow_ratio").is_none());
        assert!(json.get("long_break_every_n").is_none());
    }

    #[test]
    fn validate_id_allows_custom_uuid() {
        assert!(validate_id("custom-550e8400-e29b-41d4-a716-446655440000").is_ok());
        assert!(validate_id("../etc/passwd").is_err());
        assert!(validate_id("").is_err());
    }
}
