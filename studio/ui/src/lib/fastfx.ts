// Live versions of the export's effects for fast playback: the grade,
// adjustment layers, impacts, image overlays and cinematic bars are drawn
// as CSS layers over the WebView's own video, following engine/render.rs.
import type { NativePlan } from './api';

export interface ImageLayer { path: string; style: string }
export interface FrameFx { filter: string; transform: string; flash: number; vignette: number; tone: string; images: ImageLayer[]; bars: { top: number; bottom: number }[] }

const ease = (x: number) => { const c = Math.min(1, Math.max(0, x)); return c * c * (3 - 2 * c); };

/** Value of an image's keyframed property at `u` seconds into the image. */
function keyed(keys: number[][], u: number, column: number, base: number): number {
  if (!keys.length) return base;
  if (u <= keys[0][0]) return keys[0][column];
  for (let i = 0; i < keys.length - 1; i++) {
    const [a, b] = [keys[i], keys[i + 1]];
    if (u < b[0]) {
      if (a[6] === 1) return a[column];
      const f = (u - a[0]) / Math.max(0.0001, b[0] - a[0]);
      return a[column] + (b[column] - a[column]) * f;
    }
  }
  return keys[keys.length - 1][column];
}

export function frameFx(plan: NativePlan, t: number, W: number, H: number, fps = 30): FrameFx {
  const g = plan.grade;
  let bri = g?.brightness ?? 1, con = g?.contrast ?? 1, sat = g?.saturation ?? 1, hue = g?.hue ?? 0, blur = (g?.blur ?? 0) * H;
  let scale = g?.zoom ?? 1, tx = 0, ty = 0, flash = 0;
  for (const a of plan.adjustments ?? []) {
    if (t < a.start || t >= a.end) continue;
    bri *= Math.max(0, 1 + a.brightness); con *= a.contrast; sat *= a.saturation; hue += a.hue; blur += a.blur * H;
    const decay = Math.max(0, 1 - (t - a.start) / Math.max(0.05, a.end - a.start)) ** 2;
    flash = Math.max(flash, a.flash * decay);
    scale *= 1 + a.punch * decay + a.shake * 2;
    tx -= decay * a.shake * W * Math.sin(t * 71);
    ty -= decay * a.shake * H * Math.cos(t * 53);
  }
  if (g && g.shake > 0.0005) {
    scale *= 1 + 2 * g.shake;
    tx -= g.shake * W * Math.sin(t * 47 * g.shake_speed);
    ty -= g.shake * H * Math.sin(t * 61 * g.shake_speed + 2);
  }
  const f: string[] = [];
  if (Math.abs(bri - 1) > 0.002) f.push(`brightness(${bri.toFixed(3)})`);
  if (Math.abs(con - 1) > 0.002) f.push(`contrast(${con.toFixed(3)})`);
  if (Math.abs(sat - 1) > 0.002) f.push(`saturate(${sat.toFixed(3)})`);
  if (Math.abs(hue) > 0.2) f.push(`hue-rotate(${hue.toFixed(1)}deg)`);
  if (g?.grayscale) f.push(`grayscale(${g.grayscale})`);
  if (g?.sepia) f.push(`sepia(${g.sepia})`);
  if (g?.invert) f.push(`invert(${g.invert})`);
  if (blur > 0.05) f.push(`blur(${blur.toFixed(2)}px)`);
  const flip = `${g?.flip_h ? -1 : 1}, ${g?.flip_v ? -1 : 1}`;
  const transform = `translate(${tx.toFixed(1)}px, ${ty.toFixed(1)}px) rotate(${g?.rotation ?? 0}deg) scale(${scale.toFixed(4)}) scale(${flip})`;
  // Warm/cool tint as a soft colour wash.
  const temp = g?.temperature ?? 0, tint = g?.tint ?? 0;
  const tone = temp || tint ? `rgba(${temp > 0 ? 255 : 60}, ${tint < 0 ? 200 : 120}, ${temp < 0 ? 255 : 60}, ${Math.min(0.25, (Math.abs(temp) + Math.abs(tint)) * 0.12).toFixed(3)})` : '';

  const images: ImageLayer[] = [];
  for (const im of plan.images ?? []) {
    if (t < im.start || t >= im.end) continue;
    const u = t - im.start;
    const x = keyed(im.keys, u, 1, im.x), y = keyed(im.keys, u, 2, im.y), w = keyed(im.keys, u, 3, im.width);
    let alpha = im.opacity * keyed(im.keys, u, 4, 100) / 100;
    if (im.fade > 0) alpha *= Math.min(1, u / im.fade, (im.end - t) / im.fade);
    const rot = im.rotation + keyed(im.keys, u, 5, 0);
    const b = im.blur * H;
    images.push({ path: im.path, style: `left:${x}%;top:${y}%;width:${w}%;opacity:${alpha.toFixed(3)};transform:translate(-50%,-50%) rotate(${rot}deg);${b > 0.05 ? `filter:blur(${b.toFixed(2)}px);` : ''}` });
  }

  const bars: { top: number; bottom: number }[] = [];
  for (const b of plan.bars ?? []) {
    if (t < b.start || t >= b.end) continue;
    const closes = b.mode === 'close' || b.mode === 'open';
    const barH = closes ? H / 2 : Math.max(2, b.height * H);
    let amount = 1;
    if (b.mode === 'enter' || b.mode === 'enter_exit') amount = ease((t - b.start) / Math.max(0.01, b.enter));
    if (b.mode === 'exit' || b.mode === 'enter_exit') amount *= 1 - ease((t - (b.end - b.exit)) / Math.max(0.01, b.exit));
    if (closes) {
      const closedAt = Math.max(b.start, b.end - 1 / fps);
      const p = ease((t - b.start) / Math.max(0.000001, closedAt - b.start));
      const closed = b.mode === 'open' ? 1 - p : p;
      const base = Math.min(1, (b.height * H) / barH);
      amount = base + (1 - base) * closed;
    }
    bars.push({ top: barH * amount, bottom: barH * amount });
  }
  return { filter: f.join(' '), transform, flash, vignette: g?.vignette ?? 0, tone, images, bars };
}
