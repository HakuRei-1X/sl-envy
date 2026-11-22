# Continue from here

## Current checkpoint

Sl-Envy Native 0.8.3 is the current source. The desktop editor uses Rust and egui with Glow. C# Windows Forms provides the optional Tracks dialog. FFmpeg renders pictures, captions and MP4s using the bundled Liberation Sans faces. Rodio plays a seekable WAV from the shared audio mix. Transcription uses whisper-cli and a GGML model. The original Sl-Envy 2.1.1 script is in `reference/` in the source ZIP. The hybrid Python implementation remains in `hybrid/`.

This checkpoint ports the preset catalog and its setting-group switches, and adds text looks that can be assigned to one or several lyrics, mixed automatically, and imported. The shared caption renderer supports fade and tight background cards. The preview has Reset position for manually placed captions. Medal clips now has reference duration bins and game counts. Its duration scanner yields while the editor plays.

## Build and test

The 0.8.0 Linux suite passed 56 tests, including scoped presets, saved look and legacy import, caption card appearance and fade in preview and export, real Medal metadata and seek pixel parity. The Windows x64 build launched under Wine. White lyric panel appeared during playback while an unchecked video grade stayed active. The editor applied an alternate look mix and rendered the second cue in all caps. The Medal drawer showed two test thumbnails and their durations. Physical Windows display behavior and audible sync still need verification.

On Windows, install stable Rust, the Microsoft C++ Build Tools and Windows SDK. From the source root, run `build_windows.cmd` to build the editor and its C# helper. For a source build with just Rust, run `cargo build --release --locked`, then launch `target\release\sl-envy-native.exe`. Supply a modern FFmpeg with ASS/libass through PATH or beside the executable. Local transcription also needs whisper-cli and a GGML model. Linux media test environment variables are listed in `tests/VALIDATION.md`.

## Preview and Design in this build

Changing a Design control while playing keeps the current preview moving while edits settle. The editor then restarts picture and sound at the current playhead and keeps the last frame visible during FFmpeg startup. Applying an expensive effect can still cause a short hold. FFmpeg process waits now happen off the UI thread. The Style inspector groups its controls under Preset, Lyric row layout and Text look, with the reference's four row choices. Each inspector keeps its own scroll position.

For eligible single clips, the preview graph trims the decoded prefix before scaling, caption rendering and shutter blur. The source is still decoded from the start to retain variable-rate timing. A 59.2-second seek in the tested 1080p clip fell from 6.60 to 0.82 seconds with the bundled Windows FFmpeg under Wine, with byte-identical output frames. The regression also covers fractional trim, speed, animated text and shutter. Layered and time-dependent effects use the full graph.

## Changes in 0.8.1

The supplied GUI-pass ZIP is the source baseline. It includes the reference 2.1.1 screen recording in the workspace. Review copies of the source omit the recording. This pass includes the ZIP's rail, toolbar, opacity, shadow, glow, text blur, and word and letter reveal work. Missing Windows caption fonts now use the bundled Liberation Sans faces explicitly. Requested names stay saved with the project. The live preview caps display at 60 fps after the master picture has been rendered at project cadence. Single-frame previews and export retain the full frame rate. The timeline lane labels now have the dark column and violet edge from the recording.

Physical Windows AMD flicker still needs verification. The renderer uses Glow, and the user-provided recording is the source for further visual comparisons.

## Changes in 0.8.2

Paused canvas captions can be dragged with center snapping, or clicked to select the cue in Lyrics. The drag uses a lightweight outline, saves one edit on release, and reuses the current main style, assigned look, or existing custom cue anchor. Locked lyrics, fullscreen, playback, and motion-driven captions do not begin a drag. The drawer width and card spacing follow the reference recording's desktop layout. Filter summaries show how many clips matched.

## Changes in 0.8.3

Clicking a static caption on the paused preview opens Edit lyric beside the caption. Edit text or assign an existing look. Apply saves one undo step, and In Lyrics also opens the selected line in the inspector. Escape and Cancel discard the draft. Moving captions still use the inspector. The implementation is in `src/caption_canvas.rs`.

## Resume here

1. Continue the remaining Style appearance parity: the rest of see-through letters (`_letter_graph` grade, neon and edge lines, glow mask), reveal on keyframed lines (`anim_text_window`) and Google font download. Compare the `PRESETS`, `MIX` and `build_ass` sections of the 2.1.1 source with `src/workspace_ui/presets.rs`, `src/style_panel.rs` and `src/render.rs`. Verify installed fonts and animated looks on physical Windows.
2. Extend the canvas editor to animated captions and compare hit testing to the original on complex looks. Test focus, cue cutting and timeline placement against 2.1.1 before expanding controls.
3. Test the supplied Medal recording and a long layered HEVC edit on physical Windows. Compare scrubbing, repeated Style edits, frame pacing and audible sync. Long seek code starts at `preview_prefix_to_skip` in `src/render.rs`.
4. Compare Video FX and Overlays group layouts and the remaining track and Medal drag workflows. See `MIGRATION_PROGRESS.md` for the full checklist.
