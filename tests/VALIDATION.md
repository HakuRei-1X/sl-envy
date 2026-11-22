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
