/**
 * Folding sections and the "More options" menu. Both open with a critically damped spring (no
 * bounce) and leave the way they came: a fold closes back up, the menu slides back toward its
 * button. With reduced motion they cross-fade instead (styles.css).
 */
import { useEffect, useId, useRef, useState, type ReactNode } from "react";

/** How long the leaving animation runs before the content is removed (matches styles.css). */
export const LEAVE_MS = 180;

/**
 * A section with a header button that folds its body. `open` / `onToggle` make it controlled
 * (the morning review opens a fold when a "Look at this first" button points at it).
 */
export function Fold(props: {
  title: ReactNode;
  /** Short line beside the title ("3 answers"). */
  aside?: ReactNode;
  children: ReactNode;
  defaultOpen?: boolean;
  open?: boolean;
  onToggle?: (open: boolean) => void;
  id?: string;
  level?: 2 | 3;
  className?: string;
}) {
  const [own, setOwn] = useState(props.defaultOpen ?? false);
  const open = props.open ?? own;
  const bodyId = useId();
  const toggle = () => {
    const next = !open;
    if (props.open === undefined) setOwn(next);
    props.onToggle?.(next);
  };
  const Heading = props.level === 3 ? "h3" : "h2";
  return (
    <section className={`fold${props.className ? ` ${props.className}` : ""}`} id={props.id} data-open={open}>
      <Heading className="fold-heading">
        <button type="button" className="fold-button" aria-expanded={open} aria-controls={bodyId} onClick={toggle}>
          <span className="fold-chevron" aria-hidden="true" />
          <span className="fold-title">{props.title}</span>
          {props.aside !== undefined && <span className="fold-aside">{props.aside}</span>}
        </button>
      </Heading>
      <div className="fold-body" id={bodyId} data-open={open} inert={!open || undefined}>
        <div className="fold-inner">
          <div className="fold-content">{props.children}</div>
        </div>
      </div>
    </section>
  );
}

/** "Details" fold for error codes and technical words: closed by default, small. */
export function Details(props: { summary?: string; children: ReactNode }) {
  return (
    <details className="details-fold">
      <summary>{props.summary ?? "Details"}</summary>
      <div className="details-body">{props.children}</div>
    </details>
  );
}

/** One item of the "More options" menu. */
export interface MenuAction {
  label: string;
  onPress: () => void;
  disabled?: boolean;
}

/**
 * The "More options" button and its menu. Esc or a click elsewhere closes it; focus returns to
 * the button. The menu leaves the way it came (back toward the button).
 */
export function MoreOptions(props: { actions: MenuAction[]; label?: string; align?: "start" | "end" }) {
  const [state, setState] = useState<"closed" | "open" | "leaving">("closed");
  const wrap = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const menuId = useId();
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);

  const close = (refocus: boolean) => {
    if (timer.current) clearTimeout(timer.current);
    setState("leaving");
    timer.current = setTimeout(() => setState("closed"), LEAVE_MS);
    if (refocus) button.current?.focus();
  };
  useEffect(() => () => {
    if (timer.current) clearTimeout(timer.current);
  }, []);
  useEffect(() => {
    if (state !== "open") return;
    const first = wrap.current?.querySelector<HTMLElement>('[role="menuitem"]:not([disabled])');
    first?.focus();
    const onDown = (e: MouseEvent) => {
      if (wrap.current && !wrap.current.contains(e.target as Node)) close(false);
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, [state]);

  const items = props.actions.filter(Boolean);
  if (items.length === 0) return null;
  const onKey = (e: React.KeyboardEvent) => {
    if (e.key === "Escape") {
      e.stopPropagation();
      close(true);
      return;
    }
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    const all = [...(wrap.current?.querySelectorAll<HTMLElement>('[role="menuitem"]:not([disabled])') ?? [])];
    const at = all.indexOf(document.activeElement as HTMLElement);
    const next = all[(at + (e.key === "ArrowDown" ? 1 : -1) + all.length) % all.length];
    e.preventDefault();
    next?.focus();
  };
  return (
    <div className="more" ref={wrap} onKeyDown={onKey}>
      <button
        ref={button}
        type="button"
        className="btn btn-quiet"
        aria-haspopup="menu"
        aria-expanded={state === "open"}
        aria-controls={state === "closed" ? undefined : menuId}
        onClick={() => (state === "open" ? close(false) : setState("open"))}
      >
        {props.label ?? "More options"}
        <span className="more-caret" aria-hidden="true" />
      </button>
      {state !== "closed" && (
        <div id={menuId} role="menu" className={`menu menu-${props.align ?? "start"}`} data-state={state}>
          {items.map((a) => (
            <button
              key={a.label}
              type="button"
              role="menuitem"
              className="menu-item"
              disabled={a.disabled}
              onClick={() => {
                close(true);
                a.onPress();
              }}
            >
              {a.label}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
