# Sl-Envy Native 0.8.3

This package opens the Rust desktop editor in its own Windows window. Use Extract All, open the extracted folder, and run Sl-Envy.exe. Keep Sl-Envy.Tracks.exe, its configuration file, ffmpeg.exe and the speech folder beside the editor.

## Changes in 0.8.3

Click a static caption on the paused preview to edit its text and assigned look next to the canvas. Apply commits both as one undoable edit. In Lyrics applies the edit and selects the line in the inspector. Cancel or Escape discards the draft.

## Changes in 0.8.2

On a paused preview, drag a visible static caption to place its text anchor. Placement snaps near the center lines. Click the caption to select that lyric in the inspector. Use Undo or Reset position to restore placement. Animated positions and motion keyframes are edited in the inspector.

The Medal drawer opens wider on desktop and fits three clip cards at standard desktop widths. A filtered list shows the matching count. The preview displays “Updating preview…” while loading a new still frame.

## Changes in 0.8.1

Continues the supplied GUI pass. The Style controls include system font choices, text opacity, shadow, glow, blur, and word and letter reveal. A missing font falls back to bundled Liberation Sans. The preview limits display uploads to 60 fps while preserving the project's effects cadence. The timeline label column follows the reference recording's dark panel and violet edge.

## Changes in 0.8.0

Style includes all 43 reference presets in their original groups. Choose which setting groups a preset applies. The earlier native presets are also available. The editor applies the supported text and video settings from each preset. Several original font families, glow details, and letter effects still need porting.

Create an extra text look in Style, then assign it to a lyric or a selection in Lyrics. Mix looks alternately, in pairs, or at random. Edit one cue's appearance in Style under Customize this line. Imported projects retain supported reusable looks and per-line overrides. Text fade and background cards use the same render path as export. Reset position in the preview returns manually positioned captions to their alignment anchors.

Medal clips supports duration buckets, game counts, and a typed or selected folder. The app loads and caches durations in the background. Long preview seeks skip expensive work on discarded frames for eligible single clips.

## Changes in 0.7.9

Captions and background panels use the embedded Liberation Sans font in both preview and export. The editor can render captions on systems where the font provider has no Arial fallback. Temporary folders with spaces, apostrophes and FFmpeg filter punctuation are supported.

Open Style to change weight, italics, case and outline color. Open Position to align captions horizontally or vertically, or set a custom anchor as a percentage of the frame. Original projects retain these global settings and dragged positions on import. Older native projects still open with their saved alignment.

## Changes in 0.7.8

Apply Design settings while playback is active. The editor batches rapid edits and keeps the last picture visible while the updated preview starts. Style now puts Presets and the original four lyric row layout choices above text controls.

In Lyrics, use Ctrl-click or Shift-click to select several lines, then move, merge or delete them together. Use Tracks to lock lyrics. See MIGRATION_PROGRESS.md and CONTINUE_FROM_HERE.md for verification and remaining work.

## Changes in 0.7.7

Click Tracks on the timeline to open the C# Windows Forms panel. Show or hide video, music, lyrics, images and adjustments. Video and music have independent mute controls. Apply commits the changes to the Rust editor. Cancel keeps the previous settings. Visibility and mute settings are saved in native projects, and original track flags are restored when importing a .lyricsproj.

The Windows panel uses .NET Framework. The main editor, timeline and rendering controls still run in Rust. Video frames stay in the native playback path. The editor also has a built-in Tracks panel if the Windows Forms helper is unavailable.

## Changes in 0.7.6

Open Medal clips in the sidebar. Hover a thumbnail to play its recording silently. Click the card to add the full source to the timeline. Video decoding, thumbnails, transcription and export use background processes without console windows. The editor keeps the latest preview frame when seeking and during playback.

The ZIP includes the Windows x64 editor, FFmpeg with H.264, HEVC and subtitle support, and the local Whisper Tiny runtime. Source builders can also provide FFmpeg through PATH.

## Changes in 0.7.5

The loaded video lane shows source thumbnails and audio peaks. Drag either end of a video bar to trim. Drag its middle to move it in time or between eight track heights. Track 0 is highest during an overlap. Open Tracks to change the height of the video lane.

Split a clip, then drag its shared edge to change the cut point. Clip → Join next clip at playhead rejoins matching adjacent halves. Double-click a labeled gap to close it. Hold Shift to move later audio tracks, captions, images and slow-motion ranges with it. Clip → Close video gaps closes all video gaps together. Each gesture can be undone.

## Changes in 0.7.4

Fixed video and audio preview on FFmpeg releases that removed the older filter script option. The app checks the installed FFmpeg for the supported syntax and uses it for preview, transcription and export. Decoder errors now appear under the canvas, and a failed video preview returns the transport to its stopped state.

## Changes in 0.7.3

The editor opens with the 2.1.1 workspace rail, canvas controls, contextual inspector and timeline layout. The left preview slider adjusts listening volume. The right slider adjusts preview size. Use Transport for frame stepping and Focus to expand the canvas.

Open Media to import footage or make timed lyrics. Open Lyrics to edit cue text and timing, jump to a line, review low-confidence lines, and import or save SRT. Use Ctrl+K to search actions, arrow keys to select, Enter to run, and Escape to close. The View menu includes keyboard shortcut help.

## Changes in 0.7.2

Use +, − or 0 to zoom or fit the timeline. Drag the overview to pan. Follow keeps the playhead in view during playback. Alt+P focuses the preview and Escape returns to the workspace. Left and Right seek by 0.1 seconds or by one second with Shift.

Drag clips to reposition them. Drag lyric, image, adjustment and slow-motion bars to move them or drag their edges to trim them. Snap aligns lyric, image and adjustment edits to nearby boundaries or ruler ticks. Video and slow-motion edits snap to clip edges by default. Hold Alt while dragging to bypass snapping.

Medal clips opens a local recording browser with folder selection, game filtering, search, sorting and click-to-import. Export supports TikTok, TikTok Android, Instagram Reel and Instagram Story presets, plus custom quality and bitrate controls. Each queued job keeps its settings.

## Changes in 0.7.1

In Video FX, open Local slow motion to add an interval at the playhead. Choose repeat frames, frame blend or optical flow. Adjust the start, end and speed in the inspector. Clip duration and the audio clock stay fixed. The shutter angle and longer-shutter controls use the 2.1.1 weighting formula.

In Overlays, set rotation, blur and the fade time in milliseconds. Each image key can add a rotation offset. The legacy importer reads these effects and saved slow-motion intervals.

## Editing

- Use Media to add video, audio and overlays. In clip settings, enable Set timeline position to leave a gap or overlap clips. Track 0 is the topmost track. Clips without a fixed position follow the preceding edit.
- Use Lyrics to transcribe a file or the current timeline. Choose Impact, Word or Line and review the result before applying it. The Style inspector edits text and line timing. Media also imports and exports SRT.
- In Video FX, use Grade, Film, Frame and Stylize for whole-picture effects. Adjustment layers apply brightness, contrast, saturation, hue and blur to a time range. Overlapping adjustments stack in list order.
- Use Projects to import a 2.x .lyricsproj archive or open and save native JSON. Keep extracted source media beside the project. Unsaved edits are checkpointed every minute and on clean exit. Find drafts in Projects → Recover autosave. Ctrl+S saves and Ctrl+Z or Ctrl+Y traverses edit history when a text field is not active.
- In Export, queue MP4s. Cancel a running export or retry a failed or cancelled job from its saved settings. Completed exports replace their destination only after encoding succeeds.

## Build the source

Install stable Rust and the Microsoft C++ Build Tools with the Windows SDK. Extract the source ZIP, open PowerShell in its top folder and run build_windows.cmd, or use the following commands.

```powershell
cargo test --locked
cargo build --release --locked
.\target\release\sl-envy-native.exe
```

For transcription in a source build, copy the Windows ZIP's speech folder beside your built executable, or select whisper-cli and a GGML model in Lyrics. Other editing functions only need the editor and FFmpeg.
