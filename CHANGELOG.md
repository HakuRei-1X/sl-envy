# Sl-Envy Native 0.7.7

## 0.8.3

- Edit text and the assigned look beside the canvas. Apply commits both as one edit.
- Open the same lyric in the inspector using In Lyrics.

## 0.8.2

- Drag a static caption on the paused canvas, with center snapping and one undo step.
- Click a caption to select the line in Lyrics.
- Widen the Medal drawer and show the filtered result count.
- Show when a still preview is updating.

## 0.8.1 (uncompiled)

- Preview header: the Live frame-rate badge is a bordered pill. The top-bar project chip has a status dot, grey before a video loads and green after. The empty preview uses the reference wording, including its third line.

## Unreleased (after 0.8.0, included in 0.8.1)

- Add font selection from the 2.1.1 list. Arial draws with bundled Liberation Sans; the other installed faces are copied from the Windows font folders into the render's `fonts` directory. Families that are not installed fonts fall back to Liberation Sans.
- Add shadow size and opacity, plus separate text, outline and glow opacity, to the main style, presets and legacy import.
- Replace the fixed two-layer glow with the reference's halo, mid and bright-core layers, driven by glow size and opacity.
- Keyframed captions now fade text, outline and shadow channels separately instead of overwriting all four.
- Port word-by-word and letter-by-letter reveal (order, reveal time, per-unit fade, fade-out) into the shared caption pass, including glow layers and cards drawn once behind the line. Presets and legacy projects carry the settings. Lines with keyframes still show the whole line.
- GUI parity: timeline toolbar now follows the reference order (Split, Clip/Audio/Layers/Effects/Tracks menus with carets, Spacing slider, Snap and Follow, then zoom). The Spacing slider edits the same video lane height as the Tracks dialog. The workspace rail header has the painted sparkle tile and glowing dot, Projects shows its Ctrl S hint, and a green "Changes save automatically" tip sits under Medal clips. The timeline heading shows "N clips · M lyric lines" as in the 2.1.1 recording, and the brand name stays plain white as in that recording.
- These edits were written without a Rust toolchain and have not been compiled or run.

## 0.8.0

- Port the 43 original preset names, categories, and supported setting groups.
- Add reusable text looks, line and group assignment, automatic mixing, and legacy look import.
- Render text fade and background cards. Restore custom position with a preview control.
- Reduce composition work during eligible long seeks while retaining caption timing and shutter history.
- Add Medal folder entry, duration filtering and labels, and game counts.

## 0.7.9

- Bundle an ASS caption font and correct FFmpeg filter-path escaping.
- Port the original typography and caption positioning controls, including saved custom anchors.
- Center adjustable caption panels in the video frame as in Sl-Envy 2.1.1.

## 0.7.8

- Keep playback active through Design edits and move decoder waits off the UI thread.
- Use the original Style inspector section order and four lyric row layout choices.
- Add lyric multi-selection, group editing and a saved Lyrics lock.

Ported track visibility and group muting into the shared preview and export engine. Added a C# Windows Forms Tracks panel, preserved original project flags on import, and fixed native colors under the Windows light theme.

# Sl-Envy Native 0.7.6

Added native Medal video cards, silent hover playback, bundled FFmpeg and a Windows executable icon. Fixed stale video frames after seeking and hidden console startup for media tools.

# Sl-Envy Native 0.7.5

Ported timeline filmstrips, audio waveform display, video edge trimming, vertical track movement, shared split-edge edits, clip joining and gap closing.

# Sl-Envy Native 0.7.4

Fixed preview playback and audio preparation with FFmpeg 9. Updated export and transcription to use the same capability check.

# Sl-Envy Native 0.7.3

Updated the native workspace layout and icons, canvas controls, Media and Lyrics inspectors, timeline lanes, command palette and keyboard help.

# Sl-Envy Native 0.7.2

Ported timeline navigation, bar editing, preview focus, platform encoding presets and the local Medal folder browser.

# Sl-Envy Native 0.7.1

Added local picture-only slow motion, calibrated shutter weighting, static overlay blur, symmetric image fades and animated rotation. Added FFmpeg regression checks for these timeline changes.

# Sl-Envy Native 0.7.0 checkpoint

Ported positioned video tracks and clip fades, reference color and transform filters, adjustment layers, local timed lyrics, project recovery and export cancellation/retry. Updated the workspace layout using Python 2.1.1 as the reference. See PORTING_STATUS.md and tests/VALIDATION.md.

# Sl-Envy Native Rust v0.6.0 — legacy project migration milestone

## Added

- **Read-only import of Python Sl-Envy `.lyricsproj` files** through a new **Projects → Import original .lyricsproj** action. Original ZIP archives are never modified, and the imported edit must be saved separately as native JSON.
- **Referenced media extraction** into a separate, reusable `Sl-Envy Native Imported Media` folder beside the original archive. Only validated `media/<filename>` entries are extracted; filenames are normalized and bounded, manifest/entry sizes are limited, and media is copied via temporary files before being committed.
- **Legacy timeline conversion:** maps supported clip source-in/source-out points, ordered clip segments, muted flags, multiple songs/sound effect lanes, audio trim/volume/fades, image overlays and image position/size/opacity keyframes.
- **Legacy lyric conversion:** retains line text, timings, shared/per-line numeric keyframes (position/scale/opacity/rotation), global row layout, approximate glow and white panel settings, motion-blur sample count, and timed cinematic bars. Legacy caption font size (percentage of video height) converts to pixels at the imported output dimensions.
- **Conversion report:** informs users when a legacy project uses overlapping video layers, gaps, adjustment tracks, unsupported effects or per-line style variations that cannot yet be mapped faithfully. The report is viewable again from Projects.
- **Project UI cleanup:** collect native JSON Open/Save/Save As, legacy import and the conversion report in a single Projects menu, while retaining the quick **New** button.
- **Import safety and responsiveness:** background worker reads the ZIP and probes embedded videos. In-flight imports are discarded if the user starts another project; failed conversions leave the current edit alone.
- **Native unit tests** for nested legacy state, overlapping track warnings, safe media-member validation, and the bundled real ZIP fixture. A Python fixture smoke check is included.

## Verification performed in this environment

- `python tests/legacy_archive_smoke.py` — PASS: archive contents, legacy state, and embedded image extraction.
- `python tests/multi_audio_image_smoke.py` — PASS: shared FFmpeg timed audio tracks and animated image overlays.
- `python tests/speed_keyframe_smoke.py` — PASS: 0.25× and 2× video/audio timing, animated captions.
- `python tests/ffmpeg_audio_smoke.py` — run on Windows with FFmpeg to recheck baseline media synchronization.
- **Cannot claim a successful Rust build here:** the environment lacks `cargo`/`rustc`. Run `cargo test` and `cargo build --release` on a Windows PC; compiler issues may remain.

## Intentional migration limitations

- Video clips are still a sequential native track: legacy overlapping clips and empty timeline gaps are flattened and flagged. No pixel-exact reconstruction is claimed for layered legacy projects.
- Advanced legacy styles (custom font colors, per-line looks, glass/neon compositing), effect/adjustment tracks, local slow-motion ranges, and some image effects still need native implementations. Legacy output settings may need manual adjustment.
- Embedded source audio for clips and some high-performance media formats require physical Windows tests.
- This is a development alpha, not full feature parity with Python 2.1.1. The installed Python editor is untouched.
