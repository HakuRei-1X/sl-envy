export function timecode(seconds: number, fps: number): string {
  const rate = Math.max(1, Math.round(fps || 30));
  const total = Math.max(0, Math.floor(seconds * rate + 1e-6));
  const f = total % rate;
  const s = Math.floor(total / rate);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${pad(Math.floor(s / 3600))}:${pad(Math.floor(s / 60) % 60)}:${pad(s % 60)}:${pad(f)}`;
}

export function shortTime(seconds: number): string {
  const s = Math.max(0, seconds);
  const m = Math.floor(s / 60);
  return `${m}:${String(Math.floor(s % 60)).padStart(2, '0')}`;
}
