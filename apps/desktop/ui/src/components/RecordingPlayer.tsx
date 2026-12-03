/**
 * The player on a recording's page (docs/RECORDINGS.md section 1.5): play/pause, a scrubber,
 * the time, and 10 s back. One audio element per open recording, made here and let go when the
 * page closes (the Blob URL is revoked then, and when the case locks the page closes too).
 */
import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import { api } from "../api.ts";
import { RecordingPlayerCore, browserUrls, type PlayerState } from "../lib/player.ts";
import { formatOffset } from "../lib/recordings.ts";

/** One player for a recording, alive while the component that asked for it is. */
export function useRecordingPlayer(id: string): RecordingPlayerCore | null {
  const [core, setCore] = useState<RecordingPlayerCore | null>(null);
  useEffect(() => {
    const el = new Audio();
    el.preload = "auto";
    const c = new RecordingPlayerCore(id, el, {
      playback: (rid, force) => api.recordingPlayback(rid, force),
      audio: (rid, w) => api.recordingAudio(rid, w),
      ...browserUrls,
    });
    setCore(c);
    return () => {
      c.dispose();
      setCore(null);
    };
  }, [id]);
  return core;
}

const IDLE: PlayerState = { ready: false, playing: false, positionMs: 0, durationMs: null, error: null, clip: null };

/** The player's state, re-rendering when it changes. */
export function usePlayerState(core: RecordingPlayerCore | null): PlayerState {
  const subscribe = useCallback((cb: () => void) => (core ? core.subscribe(() => cb()) : () => undefined), [core]);
  return useSyncExternalStore(subscribe, () => core?.snapshot() ?? IDLE, () => IDLE);
}

export function RecordingPlayerBar({ core, durationMs, title }: { core: RecordingPlayerCore | null; durationMs: number | null; title: string }) {
  const st = usePlayerState(core);
  const total = st.durationMs ?? durationMs ?? 0;
  const pos = Math.min(st.positionMs, total || st.positionMs);
  return (
    <div className="player" role="group" aria-label={`Play ${title}`}>
      <button
        type="button"
        className="btn btn-primary player-play"
        onClick={() => void core?.toggle()}
        disabled={!core}
        aria-label={st.playing && !st.clip ? "Pause" : "Play"}
      >
        <span aria-hidden="true">{st.playing ? <PauseGlyph /> : <PlayGlyph />}</span>
        <span>{st.playing ? "Pause" : "Play"}</span>
      </button>
      <button type="button" className="btn btn-quiet btn-sm" onClick={() => void core?.back10()} disabled={!core}>
        10 s back
      </button>
      <input
        className="player-scrub"
        type="range"
        min={0}
        max={Math.max(1, Math.round(total / 1000))}
        step={1}
        value={Math.round(pos / 1000)}
        onChange={(e) => void core?.seek(Number(e.target.value) * 1000, st.playing)}
        aria-label="Place in the recording"
        aria-valuetext={`${formatOffset(pos)} of ${formatOffset(total)}`}
        disabled={!core || total === 0}
      />
      <span className="player-time" aria-hidden="true">
        {formatOffset(pos)} / {formatOffset(total)}
      </span>
      {st.error && (
        <p className="text-critical player-error" role="alert">
          {st.error}
        </p>
      )}
    </div>
  );
}

export function PlayGlyph() {
  return (
    <svg width="12" height="12" viewBox="0 0 12 12" fill="currentColor">
      <path d="M3 1.5v9l7.5-4.5z" />
    </svg>
  );
}

function PauseGlyph() {
  return (
    <svg width="12" height="12" viewBox="0 0 12 12" fill="currentColor">
      <rect x="2.5" y="1.5" width="2.5" height="9" rx="0.6" />
      <rect x="7" y="1.5" width="2.5" height="9" rx="0.6" />
    </svg>
  );
}

/** The microphone on recording rows and cards. */
export function MicIcon({ size = 18 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 18 18" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <rect x="6.5" y="1.5" width="5" height="9" rx="2.5" />
      <path d="M3.5 8.5a5.5 5.5 0 0 0 11 0M9 14v2.5M6 16.5h6" strokeLinecap="round" />
    </svg>
  );
}
