import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useState, type MouseEvent } from "react";
import { useTranslation } from "react-i18next";
import { api, formatClock, phaseLabel } from "../lib/api";
import { i18n } from "../lib/i18n";
import { showsPaused } from "../lib/timerLabels";
import type { AppSettings, PhaseEvent, TimerSnapshot } from "../lib/types";
import { CloseIcon } from "./CloseIcon";
import { ProgressRing } from "./ProgressRing";

/**
 * The mini timer window: the ring and the clock, on top of other windows. The whole
 * window drags it; a double-click brings Tempura up; the × (on hover or focus) closes it.
 */
export function MiniTimer() {
  const { t } = useTranslation();
  const [snap, setSnap] = useState<TimerSnapshot | null>(null);

  useEffect(() => {
    const root = document.documentElement;
    root.dataset.mini = "true";
    const look = async (s: AppSettings) => {
      root.setAttribute("data-theme", s.theme);
      if (s.locale && i18n.language !== s.locale) await i18n.changeLanguage(s.locale);
    };
    const unsubs: (() => void)[] = [];
    let gone = false;
    const keep = (u: () => void) => (gone ? u() : unsubs.push(u));
    void (async () => {
      keep(await listen<TimerSnapshot>("timer-tick", (e) => setSnap(e.payload)));
      keep(await listen<PhaseEvent>("timer-phase", (e) => setSnap(e.payload.snapshot)));
      keep(await listen<AppSettings>("settings-updated", (e) => void look(e.payload)));
      const [state, settings] = await Promise.all([api.getTimerState(), api.getSettings()]);
      if (gone) return;
      setSnap((s) => s ?? state);
      await look(settings);
    })();
    return () => {
      gone = true;
      unsubs.forEach((u) => u());
    };
  }, []);

  // Not a drag region: Tauri's would take the double-click to maximize. The second
  // press of a double-click arrives after the first one's drag, as `detail` 2.
  function onMouseDown(e: MouseEvent) {
    if (e.button !== 0) return;
    if (e.detail >= 2) void api.showMainWindow();
    else void getCurrentWindow().startDragging();
  }

  if (!snap) return null;
  const counting = snap.isFlow && snap.phase === "focus";
  const live = snap.running || snap.phase !== "idle";
  const clock = live ? formatClock(counting ? snap.elapsedSecs : snap.remainingSecs) : "––:––";
  const phase = showsPaused(snap) ? t("phase.paused") : phaseLabel(snap.phase, t);

  return (
    <div className="mini" title={t("mini.hint")} onMouseDown={onMouseDown}>
      <ProgressRing snapshot={snap} />
      <div className="mini-center">
        <p className={clock.length > 5 ? "mini-clock mini-clock--long" : "mini-clock"}>{clock}</p>
        <p className="mini-phase">{phase}</p>
      </div>
      <button
        type="button"
        className="mini-close"
        aria-label={t("mini.close")}
        title={t("mini.close")}
        onMouseDown={(e) => e.stopPropagation()}
        onClick={() => void api.setMiniTimer(false)}
      >
        <CloseIcon size={10} />
      </button>
    </div>
  );
}
