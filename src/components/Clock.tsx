interface Props {
  text: string;
  className: "clock" | "mini-clock";
  /** A placeholder says nothing to a screen reader. */
  placeholder?: boolean;
}

/**
 * The display font has no tabular figures, so each digit gets a cell of the same
 * width; otherwise the clock jiggles sideways as it ticks. WebKit exposes every cell
 * as its own item, so screen readers get the time as one hidden text instead.
 */
export function Clock({ text, className, placeholder = false }: Props) {
  return (
    <>
      {!placeholder && <p className="visually-hidden">{text}</p>}
      <p className={text.length > 5 ? `${className} ${className}--long` : className} aria-hidden="true">
        {Array.from(text, (ch, i) =>
          /[0-9–]/.test(ch) ? (
            <span key={i} className="clock-digit">
              {ch}
            </span>
          ) : (
            ch
          ),
        )}
      </p>
    </>
  );
}
