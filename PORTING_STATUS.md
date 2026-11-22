# Comparison with Sl-Envy Python 2.1.1

This checkpoint covers parts of the original editor. The Windows workspace, timing tools, inference and export engine still differ in several areas.

| Area | Implemented in the checkpoint | Remaining differences |
|---|---|---|
| Workspace | Original app mark and navigation icons, reference workspace proportions, canvas volume and size controls, keyboard command palette, Lyrics review panel, contextual inspector, preview, action search, keyboard shortcuts, preview focus, zoomable ruler, overview, playhead follow and editable bars | Many fine layout and interaction details, proxy playback, continuous clip height and locks for tracks other than Lyrics |
| Video and audio | Sequential and positioned clips, overlap priority, black gaps, clip fades, filmstrips, audio waveforms, draggable source trim handles, track reassignment, clip joining, gap closing, saved track visibility and mute, picture-only slow-motion intervals (frames, blend and optical flow), visible-clip audio, mixing and multi-track audio | Deleted ranges and full track-state and end-at-audio semantics |
| Text | Editable timed lyrics, SRT, local word-timed inference, Impact/Word/Line grouping, confidence scores and manual review | Whisper.cpp and its bundled Tiny model can produce different transcripts from faster-whisper. Vocal separation, onset refinement, published-lyrics matching, full per-line looks and advanced letter effects remain |
| Video FX | Native grade, tint, sepia, vibrance, brightness, transform, shake, stylization and film controls. Reference shutter-angle weighting and timed adjustment layers | High-frame-rate look interpolation, full effects inspector behavior |
| Images | Stills, GIF playback, rotation, fade-in/out, static blur and position, size, angle and opacity animation | Animated blur/glow and independent property easing |
| Projects | Native save, open, minute autosave, recovery, undo/redo and legacy archive import | Portable legacy write-back, complete original project library and lossless round-trip |
| Export | Shared preview/export graph, software and NVIDIA encoders, queue, cancellation and snapshot retry, platform presets, quality and bitrate controls | Batch variants, high-frame-rate interpolation and parallel render pipeline |
| Media library | Direct import, a searchable Medal folder browser, thumbnail cards and muted hover playback | Duration filters, highlight detection and highlight management |
| Distribution | Windows x64 release executable, source and local speech runtime | Physical Windows GPU, audio-device and display tests, installer and signing |

Linux media checks and the native window smoke test are recorded in tests/VALIDATION.md.

The current feature-by-feature checklist is in MIGRATION_PROGRESS.md. CONTINUE_FROM_HERE.md records the latest build and next work.
