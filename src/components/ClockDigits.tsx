/**
 * The display font has no tabular figures, so each digit gets a cell of the same
 * width; otherwise the clock jiggles sideways as it ticks.
 */
export function ClockDigits({ text }: { text: string }) {
  return Array.from(text, (ch, i) =>
    /[0-9–]/.test(ch) ? (
      <span key={i} className="clock-digit">
        {ch}
      </span>
    ) : (
      ch
    ),
  );
}
