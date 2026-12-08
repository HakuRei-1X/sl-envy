# Checkpoint verification

- Compiled and launched the native Linux GUI with software OpenGL. Compiled the optimized x86_64-pc-windows-gnu release on Linux. Physical Windows display, GPU encoding and audio-device testing are pending.
- Rust tests exercise native JSON defaults, legacy archives, subtitle timing, keyframes, audio routing and the render graph. A reference fixture compares the video effects and adjustment filter strings against the actual Python 2.1.1 functions.
- FFmpeg integration tests decode rendered frames and sound to check leading gaps, overlapping clips, hidden audio, and preview/export agreement. Another imports the supplied text/image-only project, checks its frames and exports a four-second MP4.
- The speech integration test runs the actual whisper.cpp 1.8.2 CLI and multilingual Tiny model on whisper.cpp's JFK sample through FFmpeg and checks recognized text and non-overlapping cues.
- All four Python smoke scripts from the original Rust source distribution passed.

Run cargo test --locked for the ordinary tests. With FFmpeg installed, run cargo test --locked render_media -- --ignored. The speech integration test also needs WHISPER_CLI, WHISPER_MODEL and WHISPER_SAMPLE set to paths for whisper-cli, a GGML model and the JFK sample respectively. Then run cargo test --locked -- --include-ignored.

For 0.7.3, verified the native Linux window at 1360×850, opened Ctrl+K, searched for Lyrics, pressed Enter, added a line, and inspected the narrower 850×550 layout.

Version 0.7.4 exercises the native player's paused-frame and playback requests and the audio preview worker. Set SL_ENVY_PLAYBACK_SAMPLE to an existing video with audio to run the regression with that file. By default it creates a short audiovisual fixture. The supplied 1080p HEVC/AAC recording passed on Linux with FFmpeg 7.1.5 and 9.0.2. Physical Windows audio-device and display validation remains pending.

In the 0.7.5 Linux GUI, opened a two-clip 24 fps project with a one-second gap. Verified source thumbnails and the waveform, shortened a clip by dragging its right edge, dragged it down the video lane, and double-clicked the gap. The timeline shortened from 6.000 to 4.602 seconds. Regression tests exercise split boundaries at half speed, overlapping gap closures, filmstrip sampling and waveform normalization.

In 0.7.8 the Linux desktop test loaded a moving 22-second clip with a timed lyric, played it and selected 3 equal rows from Style. The visible lyric changed from two lines to three while the playhead advanced. After applying White panel from Presets, a targeted frame sample confirmed the white panel, and successive frame captures differed. Clicking Pause while another style refresh was queued yielded identical successive frame captures. Physical Windows flicker and audible sync remain open.

For 0.7.9, the Linux suite passed 46 tests. It checks original caption formatting and position import, and verifies text and panel pixels with punctuation in the FFmpeg job path. The packaged Windows executable under Wine applied Three equal rows and White panel during playback. Screenshots confirmed the caption glyphs, panel, advancing preview, and a held image after Pause. Physical Windows display behavior and audible sync still need verification.

Sl-Envy 0.8.0 passed 56 tests. New checks cover original preset groups and scopes, look import and save, mix patterns, background card and font-face pixels, and the asynchronous Medal duration cache. The real FFmpeg variable-rate fixture matched optimized and full preview frames through EOF with a fractional source trim, changed clip speed, animated captions and a 12-frame shutter. Grain retains the full render path.

In the Windows desktop build under Wine, paging to White lyric backgrounds, leaving Video effects unchecked, and applying White lyric panel during play preserved the video grade and rendered a moving preview. Pause held two identical captures. Creating an all-caps look, assigning it and mixing alternate lines left the first cue in its main style and rendered the second cue in all caps. The Medal drawer populated two test thumbnails with 0:22 and 0:42 badges. Physical Windows audio sync and display still need testing.

The continued 0.8.1 GUI pass passed 69 tests, including FFmpeg integration
and Whisper. A graph regression verifies that the 60 fps display cap
does not change filters before the master frame. The Windows x64 release
compiled successfully.

Sl-Envy 0.8.2 passed 70 tests, including pointer-placement rounding and center snapping, FFmpeg, the supplied Medal clip, and Whisper. The Windows x64 release built successfully. In the Wine desktop smoke test, dragging moved the rendered caption, one Undo restored identical caption pixels, and clicking the caption selected the line in Lyrics. The Medal drawer displayed three real clip thumbnails and showed “1 of 3 clips” with the 30-second to one-minute filter active.

## Guided workflow feature inventory

Use a known project with video, audio, lyrics and an image to check these routes.
Open each step directly and via Back and Next. At 850×550, use the step menu
and scroll the inspector. At 1360×850, use the visible step buttons. In Edit,
check that Media Bin is open by default at 1360×850 and can be opened at 850×550.

| Surface | Controls and gestures to verify |
| --- | --- |
| Shared shell | Project name and project menu, Save and Save As, save status, Undo and Redo, Ctrl+K, keyboard shortcuts, View, Lite, ambient and reduced motion, preview focus, window controls, editor and preview fullscreen. |
| Shared monitor | Play and pause, frame stepping, scrub, timecode entry, preview mute and zoom, caption click, context edit and drag, and empty-project actions. |
| Project & Media | New, native open, legacy import and report, autosave list and restore, video, audio, image and main song import, replace-or-add drop prompt, media search/filter and selection, Medal directory/rescan/filter/thumbnail/preview/import. |
| Edit and full timeline | Clip properties, trim grips, fade handles, drag/move/reorder, split/join/duplicate/copy/paste/delete, raising/lowering tracks, gap seek/closure, waveform and filmstrip, ruler/overview, zoom/fit/follow, snapping, beat analysis, track visibility and size, speed and timed speed. |
| Audio | Main song and track selection, add and remove tracks/song, gain, mute, fades, source and timeline in/out, clip audio mute and detach, project routing and length, and transcription from a selected track. |
| Lyrics | SRT import, transcription source/model/language/mode/alignment/cancel/apply, cue selection and marquee, timing nudges, review and audition, creation/merge/deletion, cue lock and direct preview placement. |
| Look & Motion | Lyric typography/line layout/shading/backgrounds, built-in presets and scopes, saved/imported looks and selection assignment/mixing, animation and keyframes, video effects/adjustments/motion blur, chroma sampling and matte modes, foreground AI, image placement/size/opacity/timing/animation, cinematic bars and ranges. |
| Export | Frame rate, size/aspect presets, encoding/range/hardware settings, video and SRT outputs, queue, progress, cancellation, failure display, removal and retry. |

The Rust UI checks exercise step navigation at both widths and preservation
of lyric/audio selections. The render integration checks cover legacy import
and rendered audio, caption and effects parity independently of the layout.
