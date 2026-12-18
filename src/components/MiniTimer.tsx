import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useRef, useState, type MouseEvent } from "react";
import { useTranslation } from "react-i18next";
import { api, formatClock, phaseLabel } from "../lib/api";
import { i18n } from "../lib/i18n";
import { showsPaused } from "../lib/timerLabels";
import type { AppSettings, PhaseEvent, TimerSnapshot } from "../lib/types";
import { ClockDigits } from "./ClockDigits";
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

  // Not a drag region: the drag starts only once the pointer moves. Started on the
  // press, the window manager takes the pointer (X11), and the second click of a
  // double-click never reaches the page.
  const press = useRef<{ x: number; y: number } | null>(null);
  // A release anywhere ends the press: on the see-through corners, outside the
  // disc, or after the window lost focus.
  useEffect(() => {
    const end = () => (press.current = null);
    window.addEventListener("mouseup", end);
    window.addEventListener("blur", end);
    return () => {
      window.removeEventListener("mouseup", end);
      window.removeEventListener("blur", end);
    };
  }, []);
  function onMouseDown(e: MouseEvent) {
    if (e.button === 0) press.current = { x: e.screenX, y: e.screenY };
  }
  function onMouseMove(e: MouseEvent) {
    const from = press.current;
    if (!from || (e.buttons & 1) === 0) {
      press.current = null;
      return;
    }
    if (Math.abs(e.screenX - from.x) + Math.abs(e.screenY - from.y) < 4) return;
    press.current = null;
    void getCurrentWindow().startDragging();
  }

  if (!snap) return null;
  const counting = snap.isFlow && snap.phase === "focus";
  const live = snap.running || snap.phase !== "idle";
  const clock = live ? formatClock(counting ? snap.elapsedSecs : snap.remainingSecs) : "––:––";
  const phase = showsPaused(snap) ? t("phase.paused") : phaseLabel(snap.phase, t);

  return (
    <div
      className="mini"
      title={t("mini.hint")}
      onMouseDown={onMouseDown}
      onMouseMove={onMouseMove}
      onDoubleClick={() => void api.showMainWindow()}
    >
      <ProgressRing snapshot={snap} />
      <div className="mini-center">
        <p className={clock.length > 5 ? "mini-clock mini-clock--long" : "mini-clock"}>
          <ClockDigits text={clock} />
        </p>
        <p className="mini-phase">{phase}</p>
      </div>
      <button
        type="button"
        className="mini-close"
        aria-label={t("mini.close")}
        title={t("mini.close")}
        onMouseDown={(e) => {
          e.stopPropagation();
          press.current = null;
        }}
        onDoubleClick={(e) => e.stopPropagation()}
        onClick={() => void api.setMiniTimer(false)}
      >
        <CloseIcon size={10} />
      </button>
    </div>
  );
}
