// Talks to the Rust side. Outside Tauri (a plain browser) it falls back to a
// demo project so the layout can be checked without the app.
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';

export type ItemKind = 'clip' | 'lyric' | 'audio' | 'image' | 'slow' | 'adjustment' | 'cinema';
export interface ItemId { kind: ItemKind; index: number }
export interface WaveRef { path: string; from: number; rate: number }
export interface Item { id: ItemId | null; name: string; start: number; end: number; track: number; wave?: WaveRef | null }
export interface Wave { peaks: number[]; pps: number }
export type Handle = 'left' | 'body' | 'right';
export interface Update { project: ProjectView; can_undo: boolean; can_redo: boolean; status: string }
export type Edit =
  | { op: 'times'; item: ItemId; start: number; end: number; track_delta?: number }
  | { op: 'split'; at: number; snap_beats: boolean }
  | { op: 'delete'; item: ItemId }
  | { op: 'set'; item: ItemId; key: string; value: number | boolean | string }
  | { op: 'texts'; changes: [number, string][] }
  | { op: 'look'; key: string; value: number | boolean | string }
  | { op: 'tool'; name: string; at?: number; value?: unknown }
  | { op: 'undo' } | { op: 'redo' };
export interface DragRequest { item: ItemId; handle: Handle; delta: number; scale: number; snap: boolean; snap_beats: boolean; playhead: number; bypass: boolean }
export interface DragResult { start: number; end: number; snapped: [number, string] | null }
export interface MediaItem { name: string; path?: string; kind: 'video' | 'audio' | 'image'; color: string | null }
export interface ProjectView {
  name: string; path: string; duration: number; fps: number; width: number; height: number;
  media: MediaItem[]; clips: Item[]; lyrics: Item[]; audio: Item[]; images: Item[]; effects: Item[]; beats: number[];
  tracks?: Record<string, boolean>;
}
export interface FrameEvent { id: number; at: number; ms: number; error: string | null }

export const inTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

export async function openProject(path?: string): Promise<Update | null> {
  if (!inTauri) return demo.open();
  return invoke<Update | null>('open_project', { path: path ?? null });
}

export async function newProject(): Promise<Update> {
  if (!inTauri) { demo.project = { ...demoProject(), name: 'New project', clips: [], lyrics: [], audio: [], images: [], effects: [], media: [], beats: [], duration: 0 }; demo.past = []; demo.future = []; return demo.update('New project'); }
  return invoke<Update>('new_project');
}

export async function importMedia(at: number): Promise<{ update: Update; added: number; errors: string[] } | null> {
  if (!inTauri) {
    const p = demo.project!;
    const start = p.clips.length ? p.clips[p.clips.length - 1].end : 0;
    p.clips.push({ id: { kind: 'clip', index: p.clips.length }, name: 'imported.mp4', start, end: start + 8, track: 0 });
    p.media.push({ name: 'imported.mp4', kind: 'video', color: null });
    p.duration = Math.max(p.duration, start + 8);
    return { update: demo.update('Imported 1 file'), added: 1, errors: [] };
  }
  return invoke('import_media', { at });
}

export async function startupProject(): Promise<Update | null> {
  if (!inTauri) return null;
  return invoke<Update | null>('startup_project');
}

export async function edit(change: Edit): Promise<Update | null> {
  if (!inTauri) return demo.edit(change);
  return invoke<Update | null>('edit', { edit: change });
}

export type Control =
  | { type: 'number'; min: number; max: number; step: number; unit: string }
  | { type: 'toggle' } | { type: 'text'; multiline: boolean } | { type: 'color' } | { type: 'info' };
export interface Property { key: string; label: string; section: string; control: Control; value: number | boolean | string }
export interface Inspection { title: string; kind: string; properties: Property[] }

export async function inspect(item: ItemId): Promise<Inspection | null> {
  if (!inTauri) return demo.inspect(item);
  return invoke<Inspection | null>('inspect', { item });
}

/** The peaks of one of the project's sound sources (null when it has none). */
export async function waveform(path: string): Promise<Wave | null> {
  if (!inTauri) return demoWave(path);
  return invoke<Wave | null>('waveform', { path });
}

function demoWave(path: string): Wave {
  let seed = [...path].reduce((a, c) => (a * 31 + c.charCodeAt(0)) >>> 0, 7);
  const random = () => ((seed = (seed * 1664525 + 1013904223) >>> 0) / 2 ** 32);
  const pps = 25;
  const peaks = Array.from({ length: 50 * pps }, (_, i) => {
    const beat = Math.exp(-((i / pps) % 0.469) * 9);
    return Math.round(Math.min(100, 30 + 45 * beat + 25 * random()));
  });
  return { peaks, pps };
}

export interface CelineDraft { title: string; lines: string[] }
export interface CelineAnswer { reply: string; drafts: CelineDraft[]; action?: string }

/** One chat turn with Céline; `history` holds "You · …" / "Envy · …" lines. */
export async function askCeline(request: string, history: string[], playhead: number): Promise<CelineAnswer> {
  if (!inTauri) {
    demoSteps.forEach((text, i) => setTimeout(() => celineListeners.forEach((f) => f(text)), 300 + i * 500));
    await new Promise((r) => setTimeout(r, 1800));
    if (/caption|lyric|bold|bigger/i.test(request)) return { reply: 'Here are two looks for the captions.', drafts: [
      { title: 'Bold and bigger', lines: ['Caption size 72 px', 'Bold on'] },
      { title: 'Clean uppercase', lines: ['Uppercase on'] }] };
    return { reply: "Hi! I can trim, retime and style your edit. Tell me what you'd like and I'll show a draft first.", drafts: [] };
  }
  return invoke<CelineAnswer>('celine', { request, history, playhead });
}
const demoSteps = ['Reading your project', 'Asking my local model', 'Checking the drafts against your project'];
const celineListeners: ((text: string) => void)[] = [];
export function onCelineStep(f: (text: string) => void) {
  if (!inTauri) { celineListeners.push(f); return () => celineListeners.splice(celineListeners.indexOf(f), 1); }
  const stop = listen<string>('celine-step', (e) => f(e.payload));
  return () => { stop.then((u) => u()); };
}
/** Céline speaks before she works ("On it: …"); it arrives while the request is still running. */
export function onCelineSay(f: (text: string) => void) {
  if (!inTauri) return () => {};
  const stop = listen<string>('celine-say', (e) => f(e.payload));
  return () => { stop.then((u) => u()); };
}
export async function previewDraft(index: number | null): Promise<void> {
  if (inTauri) await invoke('preview_draft', { index });
}
export async function keepDraft(index: number): Promise<Update> {
  if (!inTauri) return demo.update('Kept a draft from Céline');
  return invoke<Update>('keep_draft', { index });
}

export interface SongQuery { artist: string; title: string }
export interface LyricMatch { id: number; title: string; artist: string; album: string | null; duration: number | null; plain: string | null; synced: string | null }
export interface Correction { index: number; before: string; after: string }

export async function lyricGuess(): Promise<{ query: SongQuery; seconds: number | null }> {
  if (!inTauri) return { query: { artist: 'Nightfall', title: 'Afterglow' }, seconds: 45 };
  return invoke('lyric_guess');
}
export async function lyricSearch(query: string, title: string, seconds: number | null): Promise<{ found: LyricMatch[]; best: number | null }> {
  if (!inTauri) {
    await new Promise((r) => setTimeout(r, 400));
    const plain = 'Follow the light\nInto the afterglow\nWe were never alone';
    return { found: [
      { id: 1, title: 'Afterglow', artist: 'Nightfall', album: 'Night Songs', duration: 44, plain, synced: null },
      { id: 2, title: 'Afterglow (Live)', artist: 'Nightfall', album: null, duration: 230, plain, synced: null }], best: 0 };
  }
  return invoke('lyric_search', { query, title, seconds });
}
export async function lyricCheck(match: LyricMatch): Promise<{ check: { corrections: Correction[]; match_ratio: number }; published: string[] }> {
  if (!inTauri) {
    const published = (match.plain ?? '').split('\n');
    const lines = demo.project!.lyrics.map((l) => l.name);
    const corrections = lines.map((before, index) => ({ index, before, after: published[index] ?? before })).filter((c) => c.after !== c.before);
    return { check: { corrections, match_ratio: 0.9 }, published };
  }
  return invoke('lyric_check', { plain: match.plain, synced: match.synced });
}

export interface ExportEvent { progress: number | null; done: string | null; error: string | null; cancelled: boolean }
export async function exportVideo(platform: string, quality: string): Promise<string | null> {
  if (!inTauri) {
    let p = 0;
    const t = setInterval(() => {
      p = Math.min(1, p + 0.1);
      exportListeners.forEach((f) => f(p >= 1 ? { progress: 1, done: 'C:/Videos/Nightfall Edit.mp4', error: null, cancelled: false } : { progress: p, done: null, error: null, cancelled: false }));
      if (p >= 1) clearInterval(t);
    }, 150);
    return 'C:/Videos/Nightfall Edit.mp4';
  }
  return invoke<string | null>('export_video', { platform, quality });
}
const exportListeners: ((e: ExportEvent) => void)[] = [];
export function onExport(f: (e: ExportEvent) => void) {
  if (!inTauri) { exportListeners.push(f); return () => exportListeners.splice(exportListeners.indexOf(f), 1); }
  const stop = listen<ExportEvent>('export', (e) => f(e.payload));
  return () => { stop.then((u) => u()); };
}
export async function cancelExport() { if (inTauri) await invoke('cancel_export'); }
export async function reveal(path: string) { if (inTauri) await invoke('reveal', { path }); }

export async function look(): Promise<Inspection> {
  if (!inTauri) return demo.look();
  return invoke<Inspection>('look');
}

export async function drag(request: DragRequest): Promise<DragResult> {
  if (!inTauri) return demo.drag(request);
  return invoke<DragResult>('drag', { request });
}

export interface Started { sound: boolean; note: string | null }
export interface Stopped { at: number; error: string | null }

let demoTimer: ReturnType<typeof setInterval> | undefined;
let demoAt = 0;
const demoStopped: ((e: Stopped) => void)[] = [];

export async function play(at: number, width: number, height: number): Promise<Started> {
  if (inTauri) return invoke<Started>('play', { at, width: Math.round(width), height: Math.round(height) });
  clearInterval(demoTimer);
  const began = performance.now();
  const end = demo.project?.duration ?? 0;
  demoTimer = setInterval(() => {
    demoAt = at + (performance.now() - began) / 1000;
    if (demoAt >= end) { clearInterval(demoTimer); demoStopped.forEach((f) => f({ at: end, error: null })); return; }
    demoListeners.forEach((f) => f({ id: ++demoId, at: demoAt, ms: 0, error: null }));
  }, 1000 / 30);
  return { sound: false, note: null };
}

export async function pause(): Promise<number | null> {
  if (inTauri) return invoke<number | null>('pause');
  clearInterval(demoTimer);
  return demoAt;
}

export async function onStopped(f: (e: Stopped) => void): Promise<() => void> {
  if (inTauri) return listen<Stopped>('stopped', (e) => f(e.payload));
  demoStopped.push(f);
  return () => demoStopped.splice(demoStopped.indexOf(f), 1);
}

export async function onNotice(f: (text: string) => void): Promise<() => void> {
  if (inTauri) return listen<string>('notice', (e) => f(e.payload));
  return () => {};
}

export async function save(saveAs: boolean): Promise<Update | null> {
  if (!inTauri) return demo.update('Saved locally');
  return invoke<Update | null>('save', { saveAs });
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

// A small stand-in for the Rust session, for checking the page in a browser.
const demo = {
  project: null as ProjectView | null,
  past: [] as string[],
  future: [] as string[],
  open(): Update { this.project = demoProject(); this.past = []; this.future = []; return this.update('Local project'); },
  update(status = 'Unsaved changes'): Update {
    return { project: structuredClone(this.project!), can_undo: this.past.length > 0, can_redo: this.future.length > 0, status };
  },
  list(kind: ItemKind): Item[] {
    const p = this.project!;
    return kind === 'clip' ? p.clips : kind === 'lyric' ? p.lyrics : kind === 'audio' ? p.audio : kind === 'image' ? p.images : p.effects;
  },
  inspect(id: ItemId): Inspection | null {
    const item = this.list(id.kind)?.[id.index];
    if (!item) return null;
    const time = (key: string, label: string, value: number): Property =>
      ({ key, label, section: 'Timing', control: { type: 'number', min: 0, max: this.project!.duration, step: 0.01, unit: 's' }, value });
    if (id.kind === 'lyric') return { title: `Line ${id.index + 1}`, kind: 'Lyric', properties: [
      { key: 'text', label: 'Text', section: 'Line', control: { type: 'text', multiline: true }, value: item.name },
      time('start', 'Start', item.start), time('end', 'End', item.end),
      { key: 'reviewed', label: 'Reviewed', section: 'Timing', control: { type: 'toggle' }, value: false },
    ] };
    return { title: item.name, kind: id.kind === 'clip' ? 'Clip' : id.kind, properties: [
      { key: 'name', label: 'Name', section: 'Clip', control: { type: 'text', multiline: false }, value: item.name },
      { key: 'speed', label: 'Speed', section: 'Speed', control: { type: 'number', min: 0.25, max: 2, step: 0.05, unit: '×' }, value: 1 },
      { key: 'muted', label: "Mute this clip's audio", section: 'Speed', control: { type: 'toggle' }, value: false },
      { key: 'fade_in', label: 'Fade in', section: 'Fade', control: { type: 'number', min: 0, max: item.end - item.start, step: 0.05, unit: 's' }, value: 0 },
      { key: 'file', label: 'File', section: 'Source', control: { type: 'info' }, value: item.name },
    ] };
  },
  looks: { 'style.size': 64, 'style.bold': true, 'style.italic': false, 'style.uppercase': true, 'style.text_color': '#ffffff', 'style.outline': 3, 'style.outline_color': '#000000', 'fx.contrast': 100, 'fx.saturation': 100, 'fx.brightness': 0 } as Record<string, number | boolean | string>,
  look(): Inspection {
    const v = this.looks;
    const n = (key: string, label: string, section: string, min: number, max: number, unit = ''): Property => ({ key, label, section, control: { type: 'number', min, max, step: 1, unit }, value: v[key] });
    const t = (key: string, label: string, section: string): Property => ({ key, label, section, control: { type: 'toggle' }, value: v[key] });
    const c = (key: string, label: string, section: string): Property => ({ key, label, section, control: { type: 'color' }, value: v[key] });
    return { title: 'Look', kind: 'Look', properties: [
      n('style.size', 'Size', 'Captions', 6, 320, 'px'), t('style.bold', 'Bold', 'Captions'), t('style.italic', 'Italic', 'Captions'), t('style.uppercase', 'Uppercase', 'Captions'),
      c('style.text_color', 'Text color', 'Captions'), n('style.outline', 'Outline', 'Outline & shadow', 0, 30, 'px'), c('style.outline_color', 'Outline color', 'Outline & shadow'),
      n('fx.brightness', 'Brightness', 'Color', -50, 50), n('fx.contrast', 'Contrast', 'Color', 50, 200, '%'), n('fx.saturation', 'Saturation', 'Color', 0, 300, '%'),
    ] };
  },
  drag(r: DragRequest): DragResult {
    const item = this.list(r.item.kind)[r.item.index];
    const len = item.end - item.start;
    if (r.handle === 'body') return { start: Math.max(0, item.start + r.delta), end: Math.max(0, item.start + r.delta) + len, snapped: null };
    if (r.handle === 'left') return { start: Math.min(item.end - 0.1, Math.max(0, item.start + r.delta)), end: item.end, snapped: null };
    return { start: item.start, end: Math.max(item.start + 0.1, item.end + r.delta), snapped: null };
  },
  edit(change: Edit): Update | null {
    const p = this.project!;
    if (change.op === 'undo' || change.op === 'redo') {
      const [from, to] = change.op === 'undo' ? [this.past, this.future] : [this.future, this.past];
      const state = from.pop();
      if (!state) return null;
      to.push(JSON.stringify(p));
      this.project = JSON.parse(state);
      return this.update();
    }
    this.past.push(JSON.stringify(p));
    this.future = [];
    if (change.op === 'times') Object.assign(this.list(change.item.kind)[change.item.index], { start: change.start, end: change.end });
    if (change.op === 'delete') this.list(change.item.kind).splice(change.item.index, 1);
    if (change.op === 'look') this.looks[change.key] = change.value;
    if (change.op === 'texts') for (const [i, text] of change.changes) p.lyrics[i].name = text;
    if (change.op === 'set') {
      const item = this.list(change.item.kind)[change.item.index];
      if (change.key === 'text' || change.key === 'name') item.name = String(change.value);
      else if (change.key === 'start' || change.key === 'end') item[change.key] = Number(change.value);
    }
    if (change.op === 'tool') {
      const t = (p.tracks ??= { show_video: true, mute_video: false, show_audio: true, mute_audio: false, show_lyrics: true, lock_lyrics: false, show_images: true, show_adjustments: true, mix_game_audio: false });
      if (change.name in t) t[change.name] = typeof change.value === 'boolean' ? change.value : !t[change.name];
      else if (change.name === 'snap_cuts' || change.name === 'cut_beats' || change.name === 'join' || change.name === 'close_gaps' || change.name === 'bars') { /* desktop only */ }
    }
    if (change.op === 'split') {
      const i = p.clips.findIndex((c) => change.at > c.start + 0.05 && change.at < c.end - 0.05);
      if (i < 0) { this.past.pop(); return null; }
      p.clips.splice(i + 1, 0, { ...p.clips[i], start: change.at });
      p.clips[i].end = change.at;
    }
    for (const kind of ['clip', 'lyric', 'audio', 'image'] as ItemKind[]) this.list(kind).forEach((it, index) => { if (it.id) it.id = { kind, index }; });
    p.effects.forEach((it) => { if (it.id) it.id = { kind: it.id.kind, index: p.effects.filter((e) => e.id?.kind === it.id!.kind).indexOf(it) }; });
    return this.update();
  },
};

function demoProject(): ProjectView {
  const beats = Array.from({ length: 96 }, (_, i) => 0.25 + i * 0.469);
  return {
    name: 'Nightfall Edit', path: 'demo', duration: 45, fps: 30, width: 1920, height: 1080,
    media: ['tour.mp4', 'afterglow.mp4', 'nightfall.wav', 'b-roll 01.mp4', 'b-roll 02.mp4', 'crowd.mp4', 'stage.mp4', 'drone.mp4', 'logo.png']
      .map((name) => ({ name, kind: name.endsWith('.wav') ? 'audio' : name.endsWith('.png') ? 'image' : 'video', color: null })),
    clips: [
      { id: { kind: 'clip', index: 0 }, name: 'tour.mp4', start: 0, end: 13, track: 0, wave: { path: 'tour.mp4', from: 2, rate: 1 } },
      { id: { kind: 'clip', index: 1 }, name: 'afterglow.mp4', start: 13, end: 33, track: 0 },
      { id: { kind: 'clip', index: 2 }, name: 'b-roll 01.mp4', start: 33, end: 45, track: 0 },
    ],
    lyrics: [
      { id: { kind: 'lyric', index: 0 }, name: 'FOLLOW THE LIGHT', start: 4.5, end: 12.5, track: 0 },
      { id: { kind: 'lyric', index: 1 }, name: 'INTO THE AFTERGLOW', start: 15, end: 24, track: 0 },
      { id: { kind: 'lyric', index: 2 }, name: 'WE WERE NEVER ALONE', start: 27, end: 35, track: 0 },
    ],
    audio: [{ id: null, name: 'nightfall.wav', start: 0, end: 45, track: 0, wave: { path: 'nightfall.wav', from: 0, rate: 1 } }],
    images: [],
    effects: [
      { id: { kind: 'adjustment', index: 0 }, name: 'Impact hit', start: 13, end: 13.45, track: 0 },
      { id: { kind: 'adjustment', index: 1 }, name: 'Flash', start: 33, end: 33.3, track: 0 },
      { id: { kind: 'slow', index: 0 }, name: 'Slow 50%', start: 20, end: 23, track: 0 },
    ],
    beats,
  };
}

export interface AiPrefs { ai_provider: number; ai_model_path: string; ai_url: string; ai_model: string; ai_key: string; ai_assistant_dir: string }
export interface AiStatus { prefs: AiPrefs; found: string | null }
const demoAi: AiStatus = { prefs: { ai_provider: 0, ai_model_path: '', ai_url: 'http://localhost:11434/v1', ai_model: '', ai_key: '', ai_assistant_dir: '' }, found: null };
export async function aiSettings(): Promise<AiStatus> {
  if (!inTauri) return structuredClone(demoAi);
  return invoke<AiStatus>('ai_settings');
}
export async function setAiSettings(prefs: AiPrefs): Promise<AiStatus> {
  if (!inTauri) { demoAi.prefs = { ...prefs }; return structuredClone(demoAi); }
  return invoke<AiStatus>('set_ai_settings', { prefs });
}
export async function pickAiPath(kind: 'folder' | 'model'): Promise<string | null> {
  if (!inTauri) return kind === 'folder' ? 'C:\\Sl-Envy\\assistant' : 'C:\\Models\\my-model.gguf';
  return invoke<string | null>('pick_ai_path', { kind });
}
/** Errors Studio marks with this prefix get a "Set up Céline" button. */
export const SETUP = '[setup] ';

/** Studio draws its own title bar; these drive the frameless window. */
export async function windowAction(action: 'minimize' | 'maximize' | 'close') {
  if (!inTauri) return;
  const { getCurrentWindow } = await import('@tauri-apps/api/window');
  const w = getCurrentWindow();
  if (action === 'minimize') await w.minimize();
  else if (action === 'maximize') await w.toggleMaximize();
  else await w.close();
}

// ---- Library: Medal clips, bookmarked folders, recent projects, autosaves ----
export interface Bookmark { name: string; path: string }
export interface Places { medal: string | null; bookmarks: Bookmark[] }
export interface LibraryClip { path: string; name: string; game: string; kind: 'video' | 'audio' | 'image'; bytes: number; modified: number }
export interface RecentProject { name: string; path: string }
export interface Draft { path: string; name: string; modified: number }

const demoPlaces: Places = { medal: 'C:\\Users\\You\\Videos\\Medal\\Clips', bookmarks: [{ name: 'Edits', path: 'D:\\Edits' }] };
export async function places(): Promise<Places> {
  if (!inTauri) return structuredClone(demoPlaces);
  return invoke<Places>('places');
}
export async function addBookmark(path?: string): Promise<Places | null> {
  if (!inTauri) { demoPlaces.bookmarks.push({ name: 'Music', path: 'D:\\Music' }); return structuredClone(demoPlaces); }
  return invoke<Places | null>('add_bookmark', { path: path ?? null });
}
export async function removeBookmark(path: string): Promise<Places> {
  if (!inTauri) { demoPlaces.bookmarks = demoPlaces.bookmarks.filter((b) => b.path !== path); return structuredClone(demoPlaces); }
  return invoke<Places>('remove_bookmark', { path });
}
export async function chooseMedalFolder(): Promise<Places | null> {
  if (!inTauri) return structuredClone(demoPlaces);
  return invoke<Places | null>('choose_medal_folder');
}
export async function listFolder(path: string): Promise<LibraryClip[]> {
  if (!inTauri) {
    const now = Date.now() / 1000;
    const games = ['VALORANT', 'VALORANT', 'Counter-Strike 2', 'Fortnite', 'VALORANT', 'Counter-Strike 2'];
    return Array.from({ length: 14 }, (_, i) => ({ path: `${path}\\clip${i}.mp4`, name: `${games[i % 6]} ${new Date((now - i * 5400) * 1000).toLocaleDateString()} ${i + 1}`,
      game: path.includes('Medal') ? games[i % 6] : '', kind: 'video' as const, bytes: 4e7 + i * 1e6, modified: now - i * 5400 }));
  }
  return invoke<LibraryClip[]>('list_folder', { path });
}
export function thumbUrl(path: string): string {
  if (!inTauri) return '';
  const windows = navigator.userAgent.includes('Windows');
  return (windows ? 'http://slenvy.localhost/thumb' : 'slenvy://localhost/thumb') + '?path=' + encodeURIComponent(path);
}
export async function importPaths(paths: string[], at: number): Promise<{ update: Update; added: number; errors: string[] }> {
  if (!inTauri) {
    if (!demo.project) demo.open();
    const p = demo.project!;
    for (const path of paths) {
      const name = path.split('\\').pop()!;
      const start = p.clips.length ? p.clips[p.clips.length - 1].end : 0;
      p.clips.push({ id: { kind: 'clip', index: p.clips.length }, name, start, end: start + 8, track: 0 });
      p.media.push({ name, kind: 'video', color: null });
      p.duration = Math.max(p.duration, start + 8);
    }
    return { update: demo.update(), added: paths.length, errors: [] };
  }
  return invoke('import_paths', { paths, at });
}
export async function recentProjects(): Promise<RecentProject[]> {
  if (!inTauri) return [{ name: 'Nightfall Edit', path: 'D:\\Edits\\nightfall.json' }, { name: 'Ace montage', path: 'D:\\Edits\\ace.json' }];
  return invoke<RecentProject[]>('recent_projects');
}
export async function autosaves(): Promise<Draft[]> {
  if (!inTauri) return [{ path: 'Edit-1.json', name: 'Nightfall Edit', modified: Date.now() / 1000 - 600 }];
  return invoke<Draft[]>('autosaves');
}
export async function openAutosave(path: string): Promise<Update> {
  if (!inTauri) return demo.open();
  return invoke<Update>('open_autosave', { path });
}
export function ago(seconds: number): string {
  const d = Date.now() / 1000 - seconds;
  if (d < 90) return 'just now';
  if (d < 3600) return `${Math.round(d / 60)} min ago`;
  if (d < 86400) return `${Math.round(d / 3600)} h ago`;
  if (d < 86400 * 7) return `${Math.round(d / 86400)} d ago`;
  return new Date(seconds * 1000).toLocaleDateString();
}
export async function importSrt(): Promise<Update | null> {
  if (!inTauri) return demo.update();
  return invoke<Update | null>('import_srt');
}
export async function exportSrt(): Promise<string | null> {
  if (!inTauri) return 'Nightfall Edit.srt';
  return invoke<string | null>('export_srt');
}
/** Files dropped onto the window. */
export async function onDropFiles(f: (paths: string[]) => void): Promise<() => void> {
  if (!inTauri) return () => {};
  const { getCurrentWebview } = await import('@tauri-apps/api/webview');
  return getCurrentWebview().onDragDropEvent((e) => { if (e.payload.type === 'drop' && e.payload.paths.length) f(e.payload.paths); });
}
/** A URL the page can play a local media file from. */
export async function mediaUrl(path: string): Promise<string> {
  if (!inTauri) return (globalThis as { __demoPlan?: unknown }).__demoPlan ? path : '';
  const { convertFileSrc } = await import('@tauri-apps/api/core');
  return convertFileSrc(path);
}

// ---- Céline in her own window ----
export async function popOutCeline(onclosed: () => void): Promise<boolean> {
  if (!inTauri) return false;
  const { WebviewWindow } = await import('@tauri-apps/api/webviewWindow');
  const existing = await WebviewWindow.getByLabel('celine');
  if (existing) { await existing.setFocus(); return true; }
  const w = new WebviewWindow('celine', { url: 'index.html?celine', title: 'Céline', width: 420, height: 760, minWidth: 340, minHeight: 480,
    decorations: false, shadow: true, backgroundColor: '#121115', theme: 'dark' });
  void w.once('tauri://destroyed', onclosed);
  void w.once('tauri://error', onclosed);
  return true;
}
export async function emitAll(event: string, payload?: unknown) {
  if (!inTauri) return;
  const { emit } = await import('@tauri-apps/api/event');
  await emit(event, payload);
}
export async function listenAll<T>(event: string, f: (payload: T) => void): Promise<() => void> {
  if (!inTauri) return () => {};
  return listen<T>(event, (e) => f(e.payload));
}
export const isCelineWindow = typeof location !== 'undefined' && location.search.includes('celine');
/** The viewer's live MJPEG picture stream (empty outside the app). */
export async function streamUrl(): Promise<string> {
  if (!inTauri) return '';
  return invoke<string>('stream_url');
}

// ---- Fast (native) playback ----
export interface NativeSegment { start: number; end: number; path: string; source: number; speed: number }
export interface NativeSound { path: string; start: number; source: number; length: number; speed: number; volume: number }
export interface NativePlan {
  duration: number; segments: NativeSegment[]; video_sound: boolean; sounds: NativeSound[];
  captions: { start: number; end: number; text: string }[];
  look: { size: number; bold: boolean; italic: boolean; uppercase: boolean; outline: number; outline_color: string; color: string; margin: number; vertical: 'top' | 'middle' | 'bottom'; height: number };
  grade?: NativeGrade; adjustments?: NativeAdjust[]; images?: NativeImage[]; bars?: NativeBars[];
}
export interface NativeGrade { brightness: number; contrast: number; saturation: number; hue: number; grayscale: number; sepia: number; invert: number; blur: number; vignette: number;
  zoom: number; rotation: number; flip_h: boolean; flip_v: boolean; shake: number; shake_speed: number; temperature: number; tint: number; gamma: number }
export interface NativeAdjust { start: number; end: number; brightness: number; contrast: number; saturation: number; hue: number; blur: number; shake: number; flash: number; punch: number }
export interface NativeImage { path: string; start: number; end: number; x: number; y: number; width: number; opacity: number; rotation: number; fade: number; blur: number; keys: number[][] }
export interface NativeBars { start: number; end: number; height: number; mode: string; enter: number; exit: number }
export async function nativePlan(): Promise<NativePlan | null> {
  if (!inTauri) return (globalThis as { __demoPlan?: NativePlan }).__demoPlan ?? null;
  return invoke<NativePlan>('native_plan');
}

// ---- Classic's tools: preferences, Whisper captions, beat detection, fullscreen ----
export interface Prefs { whisper_model: string; language: string; caption_mode: string; lead_in: number; word_alignment: boolean; autosave_seconds: number }
export interface PrefsView { prefs: Prefs; models: string[]; speech: string | null }
const demoPrefs: PrefsView = { prefs: { whisper_model: '', language: 'auto', caption_mode: 'impact', lead_in: 0.08, word_alignment: true, autosave_seconds: 60 }, models: ['Small'], speech: null };

export async function preferences(): Promise<PrefsView> {
  if (!inTauri) return structuredClone(demoPrefs);
  return invoke('preferences');
}
export async function setPreferences(prefs: Prefs): Promise<PrefsView> {
  if (!inTauri) { demoPrefs.prefs = { ...prefs }; return structuredClone(demoPrefs); }
  return invoke('set_preferences', { prefs });
}
export async function generateCaptions(): Promise<Update> {
  if (!inTauri) throw new Error('Whisper runs in the desktop app.');
  return invoke('generate_captions');
}
export async function cancelCaptions() { if (inTauri) await invoke('cancel_captions'); }
export async function detectBeats(): Promise<Update> {
  if (!inTauri) throw new Error('Beat detection runs in the desktop app.');
  return invoke('detect_beats');
}
export async function toggleFullscreen(): Promise<boolean> {
  if (!inTauri) {
    if (document.fullscreenElement) await document.exitFullscreen(); else await document.documentElement.requestFullscreen().catch(() => {});
    return !!document.fullscreenElement;
  }
  const { getCurrentWindow } = await import('@tauri-apps/api/window');
  const w = getCurrentWindow();
  const next = !(await w.isFullscreen());
  await w.setFullscreen(next);
  return next;
}
