// Talks to the Rust side. Outside Tauri (a plain browser) it falls back to a
// demo project so the layout can be checked without the app.
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';

export interface Item { name: string; start: number; end: number; track: number }
export interface MediaItem { name: string; kind: 'video' | 'audio' | 'image'; color: string | null }
export interface ProjectView {
  name: string; path: string; duration: number; fps: number; width: number; height: number;
  media: MediaItem[]; clips: Item[]; lyrics: Item[]; audio: Item[]; images: Item[]; beats: number[];
}
export interface FrameEvent { id: number; at: number; ms: number; error: string | null }

export const inTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

export async function openProject(path?: string): Promise<ProjectView | null> {
  if (!inTauri) return demoProject();
  return invoke<ProjectView | null>('open_project', { path: path ?? null });
}

export async function startupProject(): Promise<ProjectView | null> {
  if (!inTauri) return null;
  return invoke<ProjectView | null>('startup_project');
}

export function requestFrame(at: number, width: number, height: number) {
  if (inTauri) void invoke('request_frame', { at, width: Math.round(width), height: Math.round(height) });
  else setTimeout(() => demoListeners.forEach((f) => f({ id: ++demoId, at, ms: 0, error: null })), 30);
}

/// The URL of the newest rendered picture. On Windows, custom protocols are
/// served from http://<scheme>.localhost.
export function frameUrl(id: number): string {
  if (!inTauri) return '';
  const windows = navigator.userAgent.includes('Windows');
  return (windows ? 'http://slenvy.localhost/frame' : 'slenvy://localhost/frame') + '?id=' + id;
}

let demoId = 0;
const demoListeners: ((e: FrameEvent) => void)[] = [];
export async function onFrame(f: (e: FrameEvent) => void): Promise<() => void> {
  if (inTauri) return listen<FrameEvent>('frame', (e) => f(e.payload));
  demoListeners.push(f);
  return () => demoListeners.splice(demoListeners.indexOf(f), 1);
}

function demoProject(): ProjectView {
  const beats = Array.from({ length: 96 }, (_, i) => 0.25 + i * 0.469);
  return {
    name: 'Nightfall Edit', path: 'demo', duration: 45, fps: 30, width: 1920, height: 1080,
    media: ['tour.mp4', 'afterglow.mp4', 'nightfall.wav', 'b-roll 01.mp4', 'b-roll 02.mp4', 'crowd.mp4', 'stage.mp4', 'drone.mp4', 'logo.png']
      .map((name) => ({ name, kind: name.endsWith('.wav') ? 'audio' : name.endsWith('.png') ? 'image' : 'video', color: null })),
    clips: [
      { name: 'tour.mp4', start: 0, end: 13, track: 0 },
      { name: 'afterglow.mp4', start: 13, end: 33, track: 0 },
      { name: 'b-roll 01.mp4', start: 33, end: 45, track: 0 },
    ],
    lyrics: [
      { name: 'FOLLOW THE LIGHT', start: 4.5, end: 12.5, track: 0 },
      { name: 'INTO THE AFTERGLOW', start: 15, end: 24, track: 0 },
      { name: 'WE WERE NEVER ALONE', start: 27, end: 35, track: 0 },
    ],
    audio: [{ name: 'nightfall.wav', start: 0, end: 45, track: 0 }],
    images: [], beats,
  };
}
