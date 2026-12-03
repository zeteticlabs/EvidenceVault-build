/** Small shared building blocks. No UI kit: plain elements with the house CSS. */
import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import type { ApiError } from "../ipc-types.ts";
import { passphraseStrength } from "../lib/strength.ts";
import { CheckIcon, VaultMark } from "./icons.tsx";

/** Page heading block: title, one sentence. */
export function PageHead(props: { title: string; lede: ReactNode; titleId?: string }) {
  return (
    <header className="page-head">
      <h1 id={props.titleId} tabIndex={-1} data-autofocus-heading>
        {props.title}
      </h1>
      <p className="lede">{props.lede}</p>
    </header>
  );
}

/** A plain-language error box. Announced to screen readers. */
export function ErrorBox(props: { error: ApiError | string | null; title?: string }) {
  if (!props.error) return null;
  const message = typeof props.error === "string" ? props.error : props.error.message;
  return (
    <div className="msg msg-error" role="alert">
      {props.title && <strong>{props.title} </strong>}
      {message}
    </div>
  );
}

/** Determinate or indeterminate progress bar with an accessible label. */
export function ProgressBar(props: { done: number | null; total: number | null; label: string }) {
  const known = props.done !== null && props.total !== null && props.total > 0;
  const pct = known ? Math.min(100, Math.round(((props.done ?? 0) / (props.total ?? 1)) * 100)) : null;
  return (
    <div
      className={`progress${pct === null ? " progress-indeterminate" : ""}`}
      role="progressbar"
      aria-label={props.label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={pct ?? undefined}
    >
      <span style={pct === null ? undefined : { width: `${pct}%` }} />
    </div>
  );
}

/** Labeled text input. */
export function TextField(props: {
  label: string;
  value: string;
  onChange: (v: string) => void;
  hint?: ReactNode;
  type?: "text" | "password" | "search" | "number";
  autoFocus?: boolean;
  invalid?: boolean;
  autoComplete?: string;
  placeholder?: string;
  inputRef?: React.Ref<HTMLInputElement>;
}) {
  const id = useId();
  const hintId = `${id}-hint`;
  return (
    <div className="field">
      <label htmlFor={id}>{props.label}</label>
      <input
        id={id}
        ref={props.inputRef}
        type={props.type ?? "text"}
        value={props.value}
        onChange={(e) => props.onChange(e.target.value)}
        autoFocus={props.autoFocus}
        data-autofocus={props.autoFocus || undefined}
        aria-invalid={props.invalid || undefined}
        aria-describedby={props.hint ? hintId : undefined}
        autoComplete={props.autoComplete ?? "off"}
        spellCheck={false}
        placeholder={props.placeholder}
      />
      {props.hint && (
        <div className="hint" id={hintId}>
          {props.hint}
        </div>
      )}
    </div>
  );
}

/** Password/passphrase field with a Show button; optional strength hint. */
export function SecretField(props: {
  label: string;
  value: string;
  onChange: (v: string) => void;
  hint?: ReactNode;
  showStrength?: boolean;
  autoFocus?: boolean;
  invalid?: boolean;
  autoComplete?: string;
}) {
  const id = useId();
  const [show, setShow] = useState(false);
  const strength = props.showStrength ? passphraseStrength(props.value) : null;
  return (
    <div className="field">
      <label htmlFor={id}>{props.label}</label>
      <div className="row" style={{ flexWrap: "nowrap", gap: 8 }}>
        <input
          id={id}
          type={show ? "text" : "password"}
          value={props.value}
          onChange={(e) => props.onChange(e.target.value)}
          autoFocus={props.autoFocus}
          data-autofocus={props.autoFocus || undefined}
          aria-invalid={props.invalid || undefined}
          aria-describedby={`${id}-hint`}
          autoComplete={props.autoComplete ?? "off"}
          spellCheck={false}
        />
        <button
          type="button"
          className="btn btn-sm"
          aria-pressed={show}
          aria-label={show ? `Hide ${props.label.toLowerCase()}` : `Show ${props.label.toLowerCase()}`}
          onClick={() => setShow((s) => !s)}
        >
          {show ? "Hide" : "Show"}
        </button>
      </div>
      <div className="hint" id={`${id}-hint`} aria-live="polite">
        {strength && strength.level !== "empty" ? (
          <span>
            <StrengthMeter score={strength.score} /> {strength.hint}
          </span>
        ) : (
          props.hint
        )}
      </div>
    </div>
  );
}

function StrengthMeter({ score }: { score: number }) {
  const label = ["", "Weak", "Fair", "Good", "Strong"][score] ?? "";
  return <strong className={score >= 3 ? "text-positive" : score === 2 ? "text-caution" : "text-critical"}>{label}.</strong>;
}

/**
 * A confirmation dialog. Focus moves into it, Tab stays inside, Esc cancels, and focus returns
 * to where it was when it closes.
 */
export function Dialog(props: {
  title: string;
  onClose: () => void;
  children: ReactNode;
  labelledBy?: string;
  /** The screen behind stays visible (dimmed), so she can see what the dialog is about. */
  light?: boolean;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const titleId = useId();
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    const el = ref.current;
    const first = el?.querySelector<HTMLElement>("input, button, select, textarea, [tabindex]:not([tabindex='-1'])");
    first?.focus();
    return () => before?.focus?.();
  }, []);
  const onKey = (e: React.KeyboardEvent) => {
    if (e.key === "Escape") {
      e.stopPropagation();
      props.onClose();
      return;
    }
    if (e.key !== "Tab" || !ref.current) return;
    const focusable = [...ref.current.querySelectorAll<HTMLElement>("input, button, select, textarea, a[href]")].filter(
      (x) => !x.hasAttribute("disabled"),
    );
    if (focusable.length === 0) return;
    const first = focusable[0];
    const last = focusable[focusable.length - 1];
    if (e.shiftKey && document.activeElement === first) {
      e.preventDefault();
      last?.focus();
    } else if (!e.shiftKey && document.activeElement === last) {
      e.preventDefault();
      first?.focus();
    }
  };
  return (
    <div className={props.light ? "dialog-backdrop dialog-backdrop-light" : "dialog-backdrop"} onKeyDown={onKey}>
      <div className="dialog" role="dialog" aria-modal="true" aria-labelledby={titleId} ref={ref}>
        <h2 id={titleId}>{props.title}</h2>
        {props.children}
      </div>
    </div>
  );
}

/** Steps of a wizard: numbered dots, done ones carry a check mark, and "Step 2 of 5" above. */
export function Steps(props: { steps: string[]; current: number; /** "Part" inside a step of her path (default "Step"). */ word?: string }) {
  return (
    <div className="steps-wrap">
      <p className="steps-count" aria-hidden="true">
        {props.word ?? "Step"} {Math.min(props.current + 1, props.steps.length)} of {props.steps.length}
      </p>
      <ol className="steps" aria-label="Steps">
        {props.steps.map((s, i) => (
          <li key={s} aria-current={i === props.current ? "step" : undefined} className={i < props.current ? "step-done" : undefined}>
            <span className="step-dot" aria-hidden="true">
              {i < props.current ? <CheckIcon size={12} /> : i + 1}
            </span>
            {i < props.current && <span className="sr-only">Done: </span>}
            {s}
          </li>
        ))}
      </ol>
    </div>
  );
}

/** The app's mark. Discreet mode shows a plain "N" so the window says nothing about a case. */
export function BrandMark(props: { discreet?: boolean }) {
  return <span className="brand-mark">{props.discreet ? "N" : <VaultMark size={18} />}</span>;
}

/**
 * Arrow keys for a `role="radiogroup"` of tile buttons: Up/Left and Down/Right move to the
 * previous or next tile and choose it, Home/End go to the ends. Pair with `radioTabIndex` so
 * Tab lands only on the chosen tile.
 */
export function radioGroupKeys(e: React.KeyboardEvent<HTMLElement>): void {
  const step = { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 }[e.key];
  const edge = e.key === "Home" ? "first" : e.key === "End" ? "last" : null;
  if (step === undefined && edge === null) return;
  const radios = [...e.currentTarget.querySelectorAll<HTMLElement>('[role="radio"]:not([disabled])')];
  if (radios.length === 0) return;
  const at = radios.indexOf(document.activeElement as HTMLElement);
  const next =
    edge === "first" ? 0 : edge === "last" ? radios.length - 1 : (Math.max(at, 0) + (step ?? 0) + radios.length) % radios.length;
  e.preventDefault();
  radios[next]?.focus();
  radios[next]?.click();
}

/** Roving tab stop: the chosen tile (or the first one when none is chosen) is the only one Tab reaches. */
export function radioTabIndex(checked: boolean, index: number, anyChecked: boolean): 0 | -1 {
  return checked || (!anyChecked && index === 0) ? 0 : -1;
}

/**
 * A whole-number field that keeps what is typed. Out-of-range or empty text shows a message
 * instead of snapping; `value` is the clamped number to use, and `settle()` (on blur) writes
 * it back into the box. Empty or non-number text falls back to the last good number.
 */
export function useWholeNumber(initial: number, min: number, max: number = Number.POSITIVE_INFINITY) {
  const [text, setText] = useState(String(initial));
  const [last, setLast] = useState(initial);
  const t = text.trim();
  const n = /^\d+$/.test(t) ? Number(t) : Number.NaN;
  const inRange = !Number.isNaN(n) && n >= min && n <= max;
  const value = Number.isNaN(n) ? last : Math.min(max, Math.max(min, n));
  const message = inRange
    ? null
    : Number.isFinite(max)
      ? `Use a whole number from ${min} to ${max}. Leaving the box uses ${value}.`
      : `Use a whole number, ${min} or more. Leaving the box uses ${value}.`;
  const change = (next: string) => {
    setText(next);
    const m = /^\d+$/.test(next.trim()) ? Number(next.trim()) : Number.NaN;
    if (!Number.isNaN(m) && m >= min && m <= max) setLast(m);
  };
  const settle = (): number => {
    setText(String(value));
    setLast(value);
    return value;
  };
  /** Replaces the text when the number changes elsewhere. */
  const reset = (v: number) => {
    setText(String(v));
    setLast(v);
  };
  return { text, change, value, message, settle, reset };
}

/**
 * Moves focus to the page heading when a screen opens, so screen readers announce it. A screen
 * that is a form to type into (unlock, backup password, new case) marks its first field with
 * `autoFocus`; then that field keeps the focus, so typing goes straight into it.
 */
export function useFocusHeading(dep: unknown): void {
  useEffect(() => {
    focusScreenStart(document);
  }, [dep]);
}

/** Focuses the screen's autofocus field if it has one, else its heading. */
export function focusScreenStart(root: ParentNode): HTMLElement | null {
  const field = root.querySelector<HTMLElement>("[data-autofocus]");
  const target = field ?? root.querySelector<HTMLElement>("[data-autofocus-heading]");
  target?.focus({ preventScroll: false });
  return target;
}
