# Build the hybrid editor

The GUI and local server live in app.py. The Rust PCM interface lives in studio_audio.rs. Its versioned C interface accepts contiguous mono float32 buffers from NumPy. FFmpeg prepares compatible viewing copies and encodes exports.

On Windows x64, use a current stable Rust toolchain and Python 3.13. Run these commands from this folder.

```powershell
rustc --edition=2021 -O --crate-type=cdylib studio_audio.rs -o studio_audio.dll
rustc --edition=2021 -O launcher.rs -o Sl-Envy.exe
python -m pip install numpy av imageio-ffmpeg pywebview psutil send2trash faster-whisper
python app.py
```

The portable launcher expects the official Windows embeddable Python under runtime and app.py next to the launcher. The released ZIP includes those files. Open /diagnostics on the local server to inspect the selected audio backend. The Speech add-on supplies faster-whisper. Its model weights download on first use.
