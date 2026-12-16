import { invoke } from "@tauri-apps/api/core";
import type { TFunction } from "i18next";
import { i18n } from "./i18n";
import type { HotkeyReport } from "./hotkeys";
import {
  DEFAULT_FLOW_RATIO,
  type AppInfo,
  type AppSettings,
  type DayStats,
  type PeriodStats,
  type ExportFormat,
  type Technique,
  type TechniqueInput,
  type TimerSnapshot,
} from "./types";

export const api = {
  getTimerState: () => invoke<TimerSnapshot>("get_timer_state"),
  start: (techniqueId?: string) =>
    invoke<TimerSnapshot>("timer_start", { techniqueId: techniqueId ?? null }),
  pause: () => invoke<TimerSnapshot>("timer_pause"),
  resume: () => invoke<TimerSnapshot>("timer_resume"),
  skip: () => invoke<TimerSnapshot>("timer_skip"),
  reset: () => invoke<TimerSnapshot>("timer_reset"),
  stop: () => invoke<TimerSnapshot>("timer_stop"),
  continueFlow: () => invoke<TimerSnapshot>("timer_continue_flow"),
  getHotkeyReport: () => invoke<HotkeyReport>("get_hotkey_report"),
  /** True once the desktop bound the shortcuts; false if the user cancelled its dialog. */
  setupPortalHotkeys: () => invoke<boolean>("setup_portal_hotkeys"),
  countAway: () => invoke<TimerSnapshot>("timer_count_away"),
  dismissAway: () => invoke<TimerSnapshot>("timer_dismiss_away"),

  listTechniques: () => invoke<Technique[]>("list_techniques"),
  createTechnique: (input: TechniqueInput) =>
    invoke<Technique>("create_technique", { input }),
  updateTechnique: (id: string, input: TechniqueInput) =>
    invoke<Technique>("update_technique", { id, input }),
  deleteTechnique: (id: string) => invoke<void>("delete_technique", { id }),

  getSettings: () => invoke<AppSettings>("get_settings"),
  updateSettings: (settings: AppSettings) =>
    invoke<AppSettings>("update_settings", { settings }),
  getSystemLocale: () => invoke<string>("get_system_locale"),

  getStats: () => invoke<DayStats>("get_stats"),
  /** Local days `from..=to` (`YYYY-MM-DD`); compared with `compare`, else the same number of days before. */
  getPeriodStats: (from: string, to: string, compare?: { from: string; to: string }) =>
    invoke<PeriodStats>("get_period_stats", {
      from,
      to,
      compareFrom: compare?.from ?? null,
      compareTo: compare?.to ?? null,
    }),
  /** Saves every session through a save dialog; resolves to the file name, or null if cancelled. */
  exportSessions: (format: ExportFormat, title: string) =>
    invoke<string | null>("export_sessions", { format, title }),
  getAppInfo: () => invoke<AppInfo>("get_app_info"),
  debugTestNotification: () => invoke<void>("debug_test_notification"),
  openFeedbackUrl: () => invoke<void>("open_feedback_url"),
  requestQuit: () => invoke<void>("request_quit"),
  hideToTray: () => invoke<void>("hide_to_tray"),
  /** Open or close the mini timer, and remember it. */
  setMiniTimer: (open: boolean) => invoke<void>("set_mini_timer", { open }),
  showMainWindow: () => invoke<void>("show_main_window"),
};

export function formatClock(totalSecs: number): string {
  const secs = Math.max(0, Math.floor(totalSecs));
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const s = secs % 60;
  if (h > 0) {
    return `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
  }
  return `${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
}

export function formatMinutes(secs: number, t: TFunction = i18n.t.bind(i18n)): string {
  const m = Math.round(secs / 60);
  if (m < 60) return t("format.minutes", { count: m });
  const h = Math.floor(m / 60);
  const rem = m % 60;
  return rem
    ? t("format.hoursMinutes", { hours: h, minutes: rem })
    : t("format.hours", { count: h });
}

export function phaseLabel(phase: string, t: TFunction = i18n.t.bind(i18n)): string {
  switch (phase) {
    case "focus":
      return t("phase.focus");
    case "short_break":
      return t("phase.short_break");
    case "long_break":
      return t("phase.long_break");
    default:
      return t("phase.idle");
  }
}

/** Human-readable focus / break / long-break summary for a technique. */
export function formatTechniqueRhythm(
  tech: Pick<
    Technique,
    "mode" | "focusSecs" | "shortBreakSecs" | "longBreakSecs" | "cyclesBeforeLong" | "flowRatio"
  >,
  t: TFunction = i18n.t.bind(i18n),
): string {
  const ratio = tech.flowRatio ?? DEFAULT_FLOW_RATIO;
  const ratioLabel = `1:${Math.round(1 / ratio)}`;

  if (tech.mode === "flowtime") {
    return t("format.flowtimeRhythm", { ratio: ratio.toFixed(2), ratioLabel });
  }

  const focus = t("format.focusMins", { count: Math.round(tech.focusSecs / 60) });
  const shortBreak = t("format.breakMins", { count: Math.round(tech.shortBreakSecs / 60) });
  const longBreak = t("format.longMins", { count: Math.round(tech.longBreakSecs / 60) });
  const cycles =
    tech.cyclesBeforeLong > 0 ? t("format.longEvery", { count: tech.cyclesBeforeLong }) : "";

  if (tech.mode === "hybrid") {
    return t("format.hybridRhythm", { focus, shortBreak, longBreak, cycles });
  }

  return t("format.classicRhythm", { focus, shortBreak, longBreak, cycles });
}
