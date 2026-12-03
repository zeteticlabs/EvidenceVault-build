/**
 * Playing a recording in the webview (docs/RECORDINGS.md section 6.4), without React so it can
 * be tested with a fake audio element. `recording_playback` says how; `recording_audio` gives
 * the bytes (the whole original file, or one 5-minute 16 kHz WAV window), wrapped in a Blob URL
 * for ONE audio element per open recording, revoked when she leaves or the case locks.
 *
 * - Seeking to a turn or clip sets `currentTime`; in Windows mode the window holding the target
 *   (`Math.floor(ms / window_ms)`) is loaded first and the seek lands inside it.
 * - An `<audio>` error in Original mode asks again with `force_windows: true` and seeks to the
 *   same second.
 * - A clip stops at its `end_ms`; `onHeard` fires once it has played 3 s or to its end.
 * - In Windows mode, the end of one window carries on into the next.
 */
import type { PlaybackInfo } from "../ipc-types.ts";
import { HEARD_MS } from "./recordings.ts";

/** The bits of HTMLAudioElement the player uses. */
export interface AudioLike {
  src: string;
  currentTime: number;
  readonly paused: boolean;
  play(): Promise<void> | void;
  pause(): void;
  load?(): void;
  removeAttribute?(name: string): void;
  addEventListener(type: string, cb: () => void): void;
  removeEventListener(type: string, cb: () => void): void;
}

/** What the player needs from the backend and the browser. */
export interface PlayerDeps {
  playback(id: string, forceWindows: boolean): Promise<PlaybackInfo>;
  audio(id: string, window: number): Promise<ArrayBuffer>;
  makeUrl(bytes: ArrayBuffer, mime: string): string;
  revokeUrl(url: string): void;
}

/** What the screen draws. */
export interface PlayerState {
  ready: boolean;
  playing: boolean;
  /** Where she is in the whole recording. */
  positionMs: number;
  durationMs: number | null;
  /** Plain words when it cannot play at all. */
  error: string | null;
  /** The clip playing now (its tag), if any. */
  clip: string | null;
}

interface ClipPlay {
  tag: string;
  startMs: number;
  endMs: number;
  heard: boolean;
}

export class RecordingPlayerCore {
  private info: PlaybackInfo | null = null;
  private window = 0;
  private url: string | null = null;
  private loading: Promise<void> | null = null;
  private clip: ClipPlay | null = null;
  private triedWindows = false;
  private disposed = false;
  private listeners = new Set<(s: PlayerState) => void>();
  private state: PlayerState = { ready: false, playing: false, positionMs: 0, durationMs: null, error: null, clip: null };
  /** Called once per clip play when it has been heard (3 s or to its end). */
  onHeard: ((tag: string) => void) | null = null;

  constructor(
    private readonly id: string,
    private readonly el: AudioLike,
    private readonly deps: PlayerDeps,
  ) {
    el.addEventListener("timeupdate", this.onTime);
    el.addEventListener("play", this.onPlayPause);
    el.addEventListener("pause", this.onPlayPause);
    el.addEventListener("ended", this.onEnded);
    el.addEventListener("error", this.onError);
  }

  /** The mode in use (null before the first load). */
  get mode(): PlaybackInfo["mode"] | null {
    return this.info?.mode ?? null;
  }

  subscribe(cb: (s: PlayerState) => void): () => void {
    this.listeners.add(cb);
    cb(this.state);
    return () => this.listeners.delete(cb);
  }

  snapshot(): PlayerState {
    return this.state;
  }

  private set(change: Partial<PlayerState>): void {
    this.state = { ...this.state, ...change };
    for (const l of this.listeners) l(this.state);
  }

  /** Absolute place in the recording from the element's time. */
  private absoluteMs(): number {
    const base = this.info?.mode === "Windows" ? this.window * this.info.window_ms : 0;
    return base + Math.round(this.el.currentTime * 1000);
  }

  private async loadWindow(window: number): Promise<void> {
    if (!this.info) return;
    const bytes = await this.deps.audio(this.id, window);
    if (this.disposed) return;
    const old = this.url;
    this.url = this.deps.makeUrl(bytes, this.info.mime);
    this.window = window;
    this.el.src = this.url;
    this.el.load?.();
    if (old) this.deps.revokeUrl(old);
  }

  /** Asks how to play it and loads the start (or the window holding `atMs`). */
  private async ensure(forceWindows = false, atMs = 0): Promise<void> {
    if (this.info && !forceWindows) return;
    if (this.loading && !forceWindows) return this.loading;
    this.loading = (async () => {
      try {
        const info = await this.deps.playback(this.id, forceWindows);
        if (this.disposed) return;
        this.info = info;
        this.set({ durationMs: info.duration_ms ?? this.state.durationMs, error: null });
        await this.loadWindow(info.mode === "Windows" ? Math.floor(atMs / Math.max(1, info.window_ms)) : 0);
        this.set({ ready: true });
      } catch (e) {
        this.set({ error: (e as { message?: string }).message ?? "This recording could not be played." });
        throw e;
      } finally {
        this.loading = null;
      }
    })();
    return this.loading;
  }

  /** Moves to `ms` in the whole recording (loading another window when needed). */
  async seek(ms: number, play = true): Promise<void> {
    await this.ensure();
    const info = this.info;
    if (!info) return;
    const target = Math.max(0, ms);
    if (info.mode === "Windows") {
      const w = Math.floor(target / Math.max(1, info.window_ms));
      if (w !== this.window) await this.loadWindow(w);
      this.el.currentTime = (target - w * info.window_ms) / 1000;
    } else {
      this.el.currentTime = target / 1000;
    }
    this.set({ positionMs: target });
    if (play) await this.playSafely();
  }

  /** play() rejects when the source cannot be played; the error event decides what happens then. */
  private async playSafely(): Promise<void> {
    try {
      await this.el.play();
    } catch {
      /* handled by onError */
    }
  }

  /** Plays one clip, stopping at its end. `tag` names it in `onHeard` (the voice number). */
  async playClip(tag: string, startMs: number, endMs: number): Promise<void> {
    this.clip = { tag, startMs, endMs, heard: false };
    this.set({ clip: tag });
    await this.seek(startMs, true);
  }

  async toggle(): Promise<void> {
    await this.ensure();
    this.clip = null;
    this.set({ clip: null });
    if (this.el.paused) await this.playSafely();
    else this.el.pause();
  }

  /** Ten seconds back. */
  async back10(): Promise<void> {
    await this.seek(Math.max(0, this.absoluteMs() - 10_000), !this.el.paused);
  }

  pause(): void {
    this.el.pause();
  }

  /** Revokes the Blob URL and lets the element go (she left the page or the case locked). */
  dispose(): void {
    this.disposed = true;
    this.el.pause();
    this.el.removeEventListener("timeupdate", this.onTime);
    this.el.removeEventListener("play", this.onPlayPause);
    this.el.removeEventListener("pause", this.onPlayPause);
    this.el.removeEventListener("ended", this.onEnded);
    this.el.removeEventListener("error", this.onError);
    if (this.url) this.deps.revokeUrl(this.url);
    this.url = null;
    this.el.removeAttribute?.("src");
    this.listeners.clear();
  }

  private onTime = (): void => {
    const pos = this.absoluteMs();
    const c = this.clip;
    if (c) {
      if (!c.heard && (pos - c.startMs >= HEARD_MS || pos >= c.endMs)) {
        c.heard = true;
        this.onHeard?.(c.tag);
      }
      if (pos >= c.endMs) {
        this.el.pause();
        this.clip = null;
        this.set({ positionMs: c.endMs, clip: null });
        return;
      }
    }
    this.set({ positionMs: pos });
  };

  private onPlayPause = (): void => {
    this.set({ playing: !this.el.paused });
  };

  private onEnded = (): void => {
    const info = this.info;
    if (info?.mode === "Windows" && info.duration_ms !== null && (this.window + 1) * info.window_ms < info.duration_ms) {
      void this.seek((this.window + 1) * info.window_ms, true);
      return;
    }
    if (this.clip && !this.clip.heard) this.onHeard?.(this.clip.tag);
    this.clip = null;
    this.set({ playing: false, clip: null });
  };

  private onError = (): void => {
    if (this.disposed) return;
    // Original mode the webview cannot play: ask again for Windows mode, same second.
    if (this.info?.mode === "Original" && !this.triedWindows) {
      this.triedWindows = true;
      const at = this.state.positionMs;
      const resume = this.state.playing || this.clip !== null;
      this.info = null;
      void this.ensure(true, at)
        .then(() => this.seek(at, resume))
        .catch(() => undefined);
      return;
    }
    this.set({ playing: false, error: "This recording could not be played on this computer. It is safe in your case." });
  };
}

/** The browser's Blob URL helpers. */
export const browserUrls = {
  makeUrl(bytes: ArrayBuffer, mime: string): string {
    return URL.createObjectURL(new Blob([bytes], { type: mime }));
  },
  revokeUrl(url: string): void {
    URL.revokeObjectURL(url);
  },
};
