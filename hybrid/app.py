#!/usr/bin/env python3
"""Sl-Envy: make lyrics from a song, style them, and export a video.

1. Drop in a song -> timed lyrics (Whisper, runs on your PC).
2. Pick a video -> live preview with text styling and video effects.
3. Export -> a copy of the video with the lyrics and effects rendered in.

Run:  python app.py     (opens http://localhost:8765)
"""
import atexit
from bisect import bisect_left, bisect_right
import hashlib
import heapq
import json
import math
import os
import queue
import re
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
import uuid
import webbrowser
from collections import deque
from fractions import Fraction
from functools import lru_cache
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, unquote

APP_VERSION = "2.1.3"
# Formerly Lyrics Studio; keep its updater location and project format for existing installs.
APP_TITLE = f"Sl-Envy {APP_VERSION} Hybrid"
BUNDLED_VERSION = globals().get("BUNDLED_VERSION", APP_VERSION)
DATA_OVERRIDE = os.environ.get("LYRICS_DATA_DIR")


def _source_version(source):
    match = re.search(r'^APP_VERSION\s*=\s*"(\d+\.\d+\.\d+)"', source, re.M)
    return match[1] if match else None


def _version_tuple(version):
    return tuple(map(int, version.split(".")))


# In-app updater: the EXE keeps a newer copy of this file here and runs it instead of the built-in one.
UPDATE_DIR = (Path(DATA_OVERRIDE) / "updates" if DATA_OVERRIDE else
              Path(os.environ.get("LOCALAPPDATA") or Path.home()) / "LyricsStudio")
UPDATE_FILE = UPDATE_DIR / "app_update.py"
if (getattr(sys, "frozen", False) and __name__ == "__main__" and UPDATE_FILE.exists()
        and not getattr(sys, "_ls_override", False) and not os.environ.get("LYRICS_NO_UPDATE")):
    try:
        _source = UPDATE_FILE.read_text("utf-8")
        _version = _source_version(_source)
        if _version and _version_tuple(_version) >= _version_tuple(APP_VERSION):
            _code = compile(_source, str(UPDATE_FILE), "exec")
            sys._ls_override = True
            exec(_code, {"__name__": "__main__", "__file__": str(UPDATE_FILE),
                         "__builtins__": __builtins__, "BUNDLED_VERSION": BUNDLED_VERSION})
            sys.exit(0)
    except Exception:   # the new version crashed on start: set it aside and fall back to the built-in one
        import traceback
        try:
            (UPDATE_DIR / "update_error.log").write_text(traceback.format_exc(), encoding="utf-8")
            UPDATE_FILE.replace(UPDATE_FILE.with_suffix(".bad"))
        except OSError:
            pass
        sys._ls_override = False

PORT = 8765
OUT_DIR = Path(DATA_OVERRIDE).expanduser().resolve() if DATA_OVERRIDE else Path.home() / "LyricsSRT"
OUT_DIR.mkdir(parents=True, exist_ok=True)

HEART = {"t": None}        # last time the open page said "I'm still here"
HEARTBEAT_TIMEOUT = 90     # seconds without a heartbeat before window mode quits
# Idle timeout: the server quits by itself after this many minutes with no activity
# (no clicks/typing in the page, no running job). 0 turns it off.
#   python app.py --idle-minutes=45     or     python app.py --no-idle
#   (or set the LYRICS_IDLE_MINUTES environment variable)
IDLE_MINUTES_DEFAULT = 30
IDLE_WARN = 60             # the page warns this many seconds before the server quits
IDLE = {"limit": IDLE_MINUTES_DEFAULT * 60, "last": time.time(), "busy": 0}
_idle_lock = threading.Lock()
SERVER = {"s": None, "stopping": False}
_server_stop_lock = threading.Lock()
WINDOW = {"w": None, "max": False, "fs": False, "hwnd": 0, "rect": None, "pre_fs": None, "frameless": False}   # the borderless window, when there is one
STATE = {}
VIDEO = {}  # the video the tools (lyrics from sound, auto-match, refine) work on right now: {"path", "name", "pcm"}
VIDEOS = {}  # every video on the timeline: id -> {"path", "name", "pcm", "info"} (each one is its own clip)
VIDEO_NAMES = {}  # {"first": name of the first video, used to name the export}
MUSIC = {}  # the song the editor is working on right now (one of MUSICS): {"path", "name", "pcm"}
MUSICS = {}  # every song added in the editor: id -> {"path", "name", "pcm"}
LYRICS = {"text": ""}  # full lyrics the user pasted, used to double-check what the model heard
SHARE = {"on": False, "key": ""}  # --share: let other devices on your network use it
PLAY = {"t": 0.0}       # last time the page said "the preview is playing" (heavy background jobs wait while it does)
PROG = {"frac": 0.0, "stage": "", "on": False, "base": 0.0, "scale": 1.0}  # export progress, read by the page
EXPORT_STOP = threading.Event()
_EXPORT_LOCK = threading.Lock()
_models = {}
_lock = threading.Lock()
IMAGES = {}  # images added in the editor: id -> file path
IMG_DIR = Path(tempfile.mkdtemp(prefix="lyrics_studio_imgs_"))
atexit.register(lambda: shutil.rmtree(IMG_DIR, ignore_errors=True))


def _idle_left():
    """Seconds until the idle timeout fires, or None when it is off or a job is running."""
    with _idle_lock:
        if not IDLE["limit"] or IDLE["busy"] > 0 or PROG["on"]:
            return None
        return max(0.0, IDLE["limit"] - (time.time() - IDLE["last"]))


def _stop_server(reason):
    """Stop serving (and so end the program). Safe to call from any thread."""
    with _server_stop_lock:
        if SERVER["stopping"]:
            return
        SERVER["stopping"] = True
    if HIGHLIGHT_JOB:
        HIGHLIGHT_JOB["stop"].set()
    print(f"Sl-Envy is shutting down: {reason}")
    win = WINDOW.get("w")
    if win is not None:
        try:
            win.destroy()
        except Exception:
            pass
    srv = SERVER["s"]
    if srv is not None:
        srv.shutdown()


def _update_target():
    """The file an update replaces: the app.py itself, or (in the EXE) the override copy."""
    if getattr(sys, "frozen", False):
        UPDATE_DIR.mkdir(parents=True, exist_ok=True)
        return UPDATE_FILE
    return Path(__file__).resolve()


def _check_update_source(data):
    """Is this really a working Sl-Envy app.py? Returns (ok, version-or-error)."""
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        return False, "That is not a Python text file."
    if "class Handler(BaseHTTPRequestHandler)" not in text or "APP_VERSION" not in text or not any(name in text for name in ("Sl-Envy", "Lyrics Studio")):
        return False, "That does not look like a Sl-Envy app.py."
    try:
        compile(text, "app.py", "exec")
    except SyntaxError as e:
        return False, f"That file has an error (line {e.lineno}), so it was not installed."
    version = _source_version(text)
    if not version:
        return False, "This update is missing a version in the form major.minor.patch."
    if getattr(sys, "frozen", False) and _version_tuple(version) < _version_tuple(BUNDLED_VERSION):
        return False, f"This app already includes a newer version ({BUNDLED_VERSION})."
    return True, version


def _install_update(data):
    tgt = _update_target()
    if tgt.exists():
        shutil.copy2(tgt, tgt.with_name(tgt.name + ".prev"))   # kept so the update can be undone
    tmp = tgt.with_name(tgt.name + ".new")
    tmp.write_bytes(data)
    os.replace(tmp, tgt)


def _rollback_update():
    """Go back to the version before the last update (in the EXE: or to the built-in one)."""
    tgt = _update_target()
    prev = tgt.with_name(tgt.name + ".prev")
    if prev.exists():
        os.replace(prev, tgt)
        return "the previous version"
    if getattr(sys, "frozen", False) and tgt.exists():
        tgt.unlink()
        return "the built-in version"
    raise RuntimeError("There is no earlier version to go back to.")


def _restart_soon():
    """Start a fresh copy (it waits for this one to finish) and stop this one."""
    time.sleep(0.6)
    env = dict(os.environ, LYRICS_RESTARTED="1")
    if getattr(sys, "frozen", False):
        cmd = [sys.executable] + sys.argv[1:]
    else:
        cmd = [sys.executable, str(Path(__file__).resolve())] + sys.argv[1:]
    flags = 0x00000008 | 0x00000200 if os.name == "nt" else 0   # DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
    try:
        subprocess.Popen(cmd, env=env, creationflags=flags, close_fds=True,
                         stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    finally:
        _stop_server("restarting after an update")


def _cleanup_temp():
    for _v in list(globals().get("PROXIES", {})):
        try:
            drop_proxy(_v)
        except Exception:
            pass
    for d in [VIDEO, MUSIC, *MUSICS.values(), *VIDEOS.values()]:
        if d.get("keep"):          # a file in the cache folder: it is reused the next time
            continue
        try:
            os.unlink(d["path"])
        except Exception:
            pass


atexit.register(_cleanup_temp)


# ----------------------------------------------------------------------------
# Transcription
# ----------------------------------------------------------------------------
def get_model(name):
    from faster_whisper import WhisperModel
    with _lock:
        if name not in _models:
            # CPU + int8 works on every machine. (GPU "auto" fails when the
            # NVIDIA CUDA libraries, e.g. cublas64_12.dll, are not installed.)
            _models[name] = WhisperModel(name, device="cpu", compute_type="int8")
        return _models[name]


def fmt_ts(t):
    ms = int(round(t * 1000))
    h, ms = divmod(ms, 3600000)
    m, ms = divmod(ms, 60000)
    s, ms = divmod(ms, 1000)
    return f"{h:02}:{m:02}:{s:02},{ms:03}"


def wrap(text, width=42):
    text = text.strip()
    if len(text) <= width:
        return text
    words, lines, cur = text.split(), [], ""
    for w in words:
        if cur and len(cur) + 1 + len(w) > width:
            lines.append(cur)
            cur = w
        else:
            cur = f"{cur} {w}".strip()
    if cur:
        lines.append(cur)
    return "\n".join(lines)


def separate_vocals(src, workdir):
    """Optional: isolate vocals with Demucs so Whisper hears lyrics, not the band."""
    cmd = [sys.executable, "-m", "demucs", "--two-stems=vocals", "-o", str(workdir), src]
    subprocess.run(cmd, check=True, capture_output=True, **_PROC_KW)
    stem = Path(src).stem
    for p in Path(workdir).rglob("vocals.*"):
        if stem in str(p):
            return str(p)
    raise RuntimeError("Demucs finished but no vocals file was found.")


def load_audio(path, sr=16000):
    """Decode any audio/video file to 16 kHz mono float32.

    Done here (instead of inside faster-whisper) so it works even when the
    installed PyAV is older than faster-whisper expects.
    """
    import numpy as np
    try:
        import av
        container = av.open(path)
        try:
            stream = next(s for s in container.streams if s.type == "audio")
            resampler = av.AudioResampler(format="s16", layout="mono", rate=sr)
            chunks = []

            def take(out):
                if out is None:
                    return
                if not isinstance(out, (list, tuple)):
                    out = [out]
                for o in out:
                    chunks.append(o.to_ndarray().reshape(-1))

            for frame in container.decode(stream):
                take(resampler.resample(frame))
            try:
                take(resampler.resample(None))
            except Exception:
                pass
        finally:
            container.close()
        if not chunks:
            raise RuntimeError("No audio found in file.")
        return np.concatenate(chunks).astype(np.float32) / 32768.0
    except Exception as av_err:
        # Fallback: system ffmpeg, if it is installed.
        ff = find_ffmpeg()
        if ff:
            cmd = [ff, "-nostdin", "-i", path, "-f", "s16le",
                   "-ac", "1", "-ar", str(sr), "-"]
            res = subprocess.run(cmd, capture_output=True, **_PROC_KW)
            if res.returncode == 0 and res.stdout:
                return np.frombuffer(res.stdout, np.int16).astype(np.float32) / 32768.0
        raise RuntimeError(f"Could not read audio: {av_err}")


def build_impact_cues(segments, max_words=3, max_chars=22, pause=0.4,
                      min_dur=0.30, tail=0.2, held=0.7, lead=0.08, hold_gap=0.4):
    """Short on-screen chunks that follow how the words are actually sung/said.

    A pause, punctuation, a held (drawn-out) word or the word limit starts a new chunk,
    so a long sentence turns into a few quick beats instead of one cluttered block.

    Timing rules:
      * a chunk appears `lead` seconds BEFORE its first word, so the fade-in is finished
        when the word is heard (text that starts exactly on the word looks late);
      * back-to-back chunks hold on screen until the next one lands (no blank flashes);
      * after a real pause the text clears shortly after the words end;
      * every chunk stays up long enough to be read, and chunks never overlap.
    """
    words = []
    for seg in segments:
        ws = seg.words or []
        for w in ws:
            t = w.word.strip()
            if t:
                words.append((float(w.start), float(w.end), t, _wp(w)))
        if not ws and seg.text.strip():
            words.append((float(seg.start), float(seg.end), seg.text.strip(), 0.5))
    words.sort(key=lambda x: x[0])
    chunks, cur = [], None
    for s, e, t, p in words:
        is_held = (e - s) > held
        if cur and (len(cur["n"]) >= max_words
                    or s - cur["end"] > pause
                    or len(cur["text"]) + 1 + len(t) > max_chars
                    or cur["held"] or is_held):
            chunks.append(cur)
            cur = None
        if cur is None:
            cur = {"start": s, "end": e, "text": t, "n": [t], "p": [p], "held": is_held, "punct": False}
        else:
            cur["text"] += " " + t
            cur["end"] = max(cur["end"], e)
            cur["n"].append(t)
            cur["p"].append(p)
            cur["held"] = cur["held"] or is_held
        if t[-1] in ",.?!;:":
            cur["punct"] = True
            chunks.append(cur)
            cur = None
    if cur:
        chunks.append(cur)

    # In a fast-sung passage, the word/pause rules above can still hand back several
    # chunks in a row with barely any time between them -- not enough to actually read
    # before the next one lands. Fold such a chunk into its neighbour (one slightly
    # longer caption beats two that flash by too fast), unless the chunk ends on a
    # held note or real punctuation, both of which are deliberate phrase breaks.
    i = 0
    while i < len(chunks) - 1:
        a, b = chunks[i], chunks[i + 1]
        if a["held"] or a["punct"]:
            i += 1
            continue
        window = b["start"] - a["start"]
        a_need = max(min_dur, len(a["text"]) / 18.0)
        if (window < a_need and len(a["n"]) + len(b["n"]) <= max_words * 2
                and len(a["text"]) + 1 + len(b["text"]) <= max_chars * 2):
            a["text"] += " " + b["text"]
            a["end"] = max(a["end"], b["end"])
            a["n"] += b["n"]
            a["p"] += b["p"]
            a["held"] = a["held"] or b["held"]
            a["punct"] = b["punct"]
            del chunks[i + 1]
            continue  # re-check the now-bigger chunk against its new neighbour
        i += 1

    # Start times: a little before the word, but never on top of the previous chunk.
    starts = []
    for c in chunks:
        st = max(0.0, c["start"] - lead)
        if starts:
            st = max(st, min(c["start"], starts[-1] + 0.12))
        starts.append(st)

    out = []
    for i, c in enumerate(chunks):
        st = starts[i]
        has_next = i + 1 < len(chunks)
        nxt = starts[i + 1] if has_next else None
        # reading time: about 18 characters/second (a comfortable subtitle pace),
        # never less than min_dur even for a single short word.
        need = max(min_dur, len(c["text"]) / 18.0)
        end = max(c["end"], st + need)
        if has_next:
            # Words sung almost back to back: keep the text up until the next chunk lands.
            # After a real pause the text clears shortly after the words end.
            if chunks[i + 1]["start"] - c["end"] < hold_gap:
                end = nxt
            else:
                end = min(end + tail, nxt)
            end = min(end, nxt)
        else:
            end += tail
        if end > st + 0.02:
            conf = conf_from_probs(c["p"])
            out.append({"start": round(st, 3), "end": round(end, 3), "text": c["text"],
                        "conf": conf, "level": conf_level(conf)})
    return out


def build_cues(segments, max_chars=84, max_dur=6.0, gap=0.8, mode="line", lead=0.08):
    """Group word timestamps into subtitle cues.

    mode: 'line' (classic long lines), 'impact' (1-3 words timed to speech)
    or 'word' (one word at a time).
    """
    if mode == "impact":
        return build_impact_cues(segments, lead=lead)
    if mode == "word":
        return build_impact_cues(segments, max_words=1, max_chars=40, lead=lead)
    def done(lst):
        for c in lst:
            ps = c.pop("p", None)
            c["conf"] = conf_from_probs(ps)
            c["level"] = conf_level(c["conf"])
        return lst

    cues, cur = [], None
    for seg in segments:
        words = seg.words or []
        if not words:
            if seg.text.strip():
                cues.append({"start": seg.start, "end": seg.end, "text": seg.text.strip(), "p": [0.5]})
            continue
        for w in words:
            t = w.word.strip()
            if not t:
                continue
            if cur and (
                w.start - cur["end"] > gap
                or len(cur["text"]) + 1 + len(t) > max_chars
                or w.end - cur["start"] > max_dur
            ):
                cues.append(cur)
                cur = None
            if cur is None:
                cur = {"start": w.start, "end": w.end, "text": t, "p": [_wp(w)]}
            else:
                cur["text"] += " " + t
                cur["end"] = w.end
                cur["p"].append(_wp(w))
            if t[-1] in ",.?!;" and len(cur["text"]) > 28:
                cues.append(cur)
                cur = None
    if cur:
        cues.append(cur)
    return done(cues)


@lru_cache(maxsize=1)
def _native_audio():
    """Load the versioned PCM library by absolute path, if it is built or bundled."""
    import ctypes
    root = Path(__file__).resolve().parent
    packaged = Path(getattr(sys, "_MEIPASS", root))
    for path in (packaged / ("studio_audio.dll" if os.name == "nt" else "libstudio_audio.so"), root / "native" / "target" / "release" / "studio_audio.dll"):
        if not path.is_file():
            continue
        try:
            lib = ctypes.CDLL(str(path.resolve()))
            lib.ls_audio_abi.argtypes = []
            lib.ls_audio_abi.restype = ctypes.c_uint32
            if lib.ls_audio_abi() != 1:
                continue
            for fn in (lib.ls_peak_blocks, lib.ls_power_blocks):
                fn.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_size_t,
                               ctypes.c_void_p, ctypes.c_size_t]
                fn.restype = ctypes.c_size_t
            return lib
        except (OSError, AttributeError):
            continue
    return None


def _audio_blocks(pcm, block, metric, *, use_native=True):
    """Peak magnitude or mean square of complete blocks of decoded mono PCM."""
    import numpy as np
    pcm = np.require(pcm, dtype=np.float32, requirements=("C", "A"))
    count = len(pcm) // block
    native = _native_audio() if use_native else None
    if native and count:
        result = np.empty(count, dtype=np.float32)
        reduce = native.ls_peak_blocks if metric == "peak" else native.ls_power_blocks
        if reduce(pcm.ctypes.data, len(pcm), block, result.ctypes.data, count) == count:
            return result
    samples = pcm[:count * block].reshape(count, block)
    if metric == "peak":
        return np.abs(samples).max(axis=1)
    return (samples ** 2).mean(axis=1)


def waveform_data(pcm, *, use_native=True):
    """Return the bounded, normalized waveform displayed in the editor."""
    if pcm is None or len(pcm) < 320:
        return {"pps": 50, "peaks": []}
    import numpy as np
    hop = 320
    grouping = max(1, math.ceil((len(pcm) // hop) / 20_000))
    peaks = _audio_blocks(pcm, hop * grouping, "peak", use_native=use_native)
    ref = float(np.percentile(peaks, 99.5)) or 1.0
    scaled = np.clip(peaks / ref, 0, 1) ** 0.6
    return {"pps": 50.0 / grouping, "peaks": np.rint(scaled * 100).astype(np.uint8).tolist()}


def probe_audio(path):
    """Check a video's audio track. Returns (info, pcm).

    pcm is the decoded 16 kHz mono audio (kept so lyrics can be made from it
    without decoding twice), or None if there is no usable audio.
    """
    import numpy as np
    has = None
    try:
        import av
        c = av.open(path)
        try:
            has = any(s.type == "audio" for s in c.streams)
        finally:
            c.close()
    except Exception:
        pass
    if has is False:
        return {"has_audio": False}, None
    try:
        pcm = load_audio(path)
    except Exception:
        return {"has_audio": False}, None
    sr = 16000
    win = sr // 2
    padded = np.pad(pcm, (0, (-len(pcm)) % win))
    frames = padded.reshape(-1, win)
    db = 20 * np.log10(np.sqrt((frames ** 2).mean(axis=1) + 1e-12))
    active = float((db > -50).mean())
    mean_db = float(20 * np.log10(np.sqrt((pcm ** 2).mean() + 1e-12)))
    info = {
        "has_audio": True,
        "duration": round(len(pcm) / sr, 1),
        "mean_db": round(mean_db, 1),
        "active_pct": int(round(active * 100)),
        "silent": active < 0.02,
    }
    return info, pcm


# ----------------------------------------------------------------------------
# Persistent cache: things that are expensive to make and never change for a given file
# (the decoded audio, the audio check, the light preview copy, project media pulled out of a
# project file). Keyed by what is inside the file, so it survives restarts and is shared by projects.
# ----------------------------------------------------------------------------
CACHE_DIR = OUT_DIR / "cache"
try:
    CACHE_LIMIT = int(float(os.environ.get("LYRICS_CACHE_GB", "8")) * (1 << 30))
except ValueError:
    CACHE_LIMIT = 8 << 30
_PROXY_VER = "4"           # changes in proxy resolution and compression invalidate cached previews


def _cache_dir(sub=None):
    d = CACHE_DIR / sub if sub else CACHE_DIR
    d.mkdir(parents=True, exist_ok=True)
    return d


def _touch(path):
    try:
        os.utime(path, None)       # recently used files are the last to be cleaned up
    except OSError:
        pass


def _fingerprint(path):
    """A cheap id for a file's content: its size plus three small slices (start, middle, end)."""
    size = os.path.getsize(path)
    h = hashlib.sha1(str(size).encode())
    with open(path, "rb") as f:
        for off in (0, max(0, size // 2 - 32768), max(0, size - 65536)):
            f.seek(off)
            h.update(f.read(65536))
    return h.hexdigest()[:24]


def _atomic_write(path, data):
    tmp = Path(str(path) + ".part")
    tmp.write_bytes(data)
    os.replace(tmp, path)


def probe_audio_cached(path):
    """probe_audio() remembered on disk. Returns (info, pcm, fingerprint). The decoded audio is stored as
    16-bit numbers, which is exactly what the decoder produces, so the result is identical to a fresh decode."""
    import numpy as np
    fp = None
    try:
        fp = _fingerprint(path)
        jp = _cache_dir("probe") / ("probe_%s.json" % fp)
        npp = _cache_dir("probe") / ("pcm_%s.npy" % fp)
        if jp.exists() and npp.exists():
            info = json.loads(jp.read_text(encoding="utf-8"))
            pcm = np.load(npp).astype(np.float32) / 32768.0
            _touch(jp)
            _touch(npp)
            return info, pcm, fp
    except Exception:
        pass
    info, pcm = probe_audio(path)
    if fp and pcm is not None:
        try:
            jp = _cache_dir("probe") / ("probe_%s.json" % fp)
            npp = _cache_dir("probe") / ("pcm_%s.npy" % fp)
            tmp = Path(str(npp) + ".part")
            with open(tmp, "wb") as f:
                np.save(f, np.clip(np.rint(pcm * 32768.0), -32768, 32767).astype(np.int16))
            os.replace(tmp, npp)
            _atomic_write(jp, json.dumps(info).encode("utf-8"))
        except Exception as e:
            print("Could not cache the audio check:", str(e)[:150])
    return info, pcm, fp


def _project_media_file(name, member):
    """A real file for one video / song / image inside a project. It is pulled out of the project file once and
    reused on every later open (the project file is only read again if it holds different data)."""
    import zipfile
    cd = _cache_dir("media")
    ext = re.sub(r"[^0-9a-z.]", "", Path(member).suffix.lower())[:8] or ".bin"
    if name == "__autosave__":
        src = AUTO_DIR / member
        st = src.stat()
        dst = cd / (hashlib.sha1(("auto|%s|%d|%d" % (src, st.st_size, st.st_mtime_ns)).encode()).hexdigest()[:24] + ext)
        if not dst.exists():
            try:
                os.link(src, dst)
            except OSError:
                tmp = Path(str(dst) + ".part")
                shutil.copyfile(src, tmp)
                os.replace(tmp, dst)
        _touch(dst)
        return dst
    with zipfile.ZipFile(_proj_path(name)) as z:
        zi = z.getinfo(member)
        dst = cd / (hashlib.sha1(("zip|%d|%d" % (zi.CRC, zi.file_size)).encode()).hexdigest()[:24] + ext)
        if dst.exists() and dst.stat().st_size == zi.file_size:
            _touch(dst)
            return dst
        tmp = Path(str(dst) + ".part")
        with z.open(zi) as fi, open(tmp, "wb") as fo:
            shutil.copyfileobj(fi, fo, 4 << 20)
        os.replace(tmp, dst)
    return dst


def _seed_media_cache(src, zi):
    """After a project is saved, make the saved video available to the next open without copying it out of the file."""
    try:
        ext = re.sub(r"[^0-9a-z.]", "", Path(zi.filename).suffix.lower())[:8] or ".bin"
        dst = _cache_dir("media") / (hashlib.sha1(("zip|%d|%d" % (zi.CRC, zi.file_size)).encode()).hexdigest()[:24] + ext)
        if not dst.exists():
            os.link(src, dst)
    except Exception:
        pass


def _prune_cache(limit=None):
    """Keep the cache folder under its size limit (oldest-used files go first). Runs once at start-up."""
    limit = CACHE_LIMIT if limit is None else limit
    try:
        if not CACHE_DIR.exists():
            return
        files, total = [], 0
        now = time.time()
        for f in CACHE_DIR.rglob("*"):
            if not f.is_file():
                continue
            try:
                st = f.stat()
            except OSError:
                continue
            stale = (f.name.endswith(".part") and now - st.st_mtime > 86400) or \
                    (f.name.startswith("tmp") and f.name.endswith("_proxy.mp4") and now - st.st_mtime > 600)
            if stale:
                try:
                    f.unlink()
                except OSError:
                    pass
                continue
            files.append((st.st_mtime, st.st_size, f))
            total += st.st_size
        if total <= limit:
            return
        busy = {str(v.get("path")) for v in list(VIDEOS.values()) + list(MUSICS.values())}
        busy |= {str(i.get("path")) for i in list(PROXIES.values())}
        for _mt, sz, f in sorted(files, key=lambda x: x[0]):
            if total <= limit * 0.85:
                break
            if str(f) in busy or f.name.endswith(".part"):
                continue
            try:
                f.unlink()
                total -= sz
            except OSError:
                pass
    except Exception as e:
        print("Cache clean-up skipped:", str(e)[:150])


def align_offset(vid, mus, sr=16000, max_sec=360, ds=4):
    """Find where the song sits inside the video's audio (GCC-PHAT correlation).

    Returns (delta, score). The song's second 0 plays at video time `delta`
    (negative: the video starts partway into the song). A score above about 8
    means a clear match.
    """
    import numpy as np

    def small(x):
        x = np.asarray(x[: sr * max_sec], dtype=np.float32)
        n = len(x) // ds * ds
        x = x[:n].reshape(-1, ds).mean(axis=1)
        return x - x.mean()

    a, b = small(vid), small(mus)
    if len(a) < 400 or len(b) < 400:
        raise RuntimeError("The audio is too short to match.")
    n = len(a) + len(b)
    nfft = 1 << (n - 1).bit_length()
    R = np.fft.rfft(a, nfft) * np.conj(np.fft.rfft(b, nfft))
    R /= np.abs(R) + 1e-9
    cc = np.fft.irfft(R, nfft)
    cc = np.concatenate((cc[nfft - (len(b) - 1):], cc[:len(a)]))
    lags = np.arange(-(len(b) - 1), len(a))
    i = int(np.argmax(cc))
    score = float((cc[i] - cc.mean()) / (cc.std() + 1e-12))
    return float(lags[i]) * ds / sr, score


HOP = 0.01  # seconds per loudness frame


class _W:
    """A word with a start and end time (plain, so it can be changed freely).
    `prob` is the model's confidence in the word (0-1); it is kept so line confidence survives edits."""
    __slots__ = ("word", "start", "end", "prob")

    def __init__(self, word, start, end, prob=None):
        self.word, self.start, self.end = word, float(start), float(end)
        self.prob = prob


class _Seg:
    def __init__(self, text, start, end, words):
        self.text, self.start, self.end, self.words = text, float(start), float(end), words


# ----------------------------------------------------------------------------
# Confidence: every lyric line gets a meter reading (High / Medium / Low)
#   High     trusted, no online check
#   Medium   some doubt, but no online check
#   Low      needs checking against published lyrics online
# Under the labels is a 0-100 score; the cut-offs are CONF_HIGH and CONF_MED.
# ----------------------------------------------------------------------------
CONF_HIGH = 90   # score at or above this: High
CONF_MED = 65    # score at or above this: Medium; below it: Low (checked online)


def _wp(w):
    """Probability (0-1) the model gave a word. Unknown counts as 0.5 (not trusted)."""
    p = getattr(w, "prob", None)
    if p is None:
        p = getattr(w, "probability", None)
    try:
        return max(0.0, min(1.0, float(p)))
    except (TypeError, ValueError):
        return 0.5


def conf_from_probs(ps):
    """Line confidence 0-100 from its word probabilities.
    A blend of the average and the weakest word, so one misheard word pulls the whole line down.
    """
    if not ps:
        return 40
    mean, low = sum(ps) / len(ps), min(ps)
    pct = int(round((0.6 * mean + 0.4 * low) * 100))
    return max(0, min(100, pct))


def conf_level(conf):
    """'high', 'medium', 'low' (needs an online check) or None when unknown."""
    if conf is None:
        return None
    if conf >= CONF_HIGH:
        return "high"
    return "medium" if conf >= CONF_MED else "low"


def review_set(cues):
    """Indexes of the lines that need an online check (rated Low, or with no rating at all)."""
    out = set()
    for i, c in enumerate(cues):
        v = c.get("conf")
        if v is None or float(v) < CONF_MED:
            out.add(i)
    return out


def conf_summary(cues):
    hi = med = low = nf = 0
    for c in cues:
        lv = conf_level(c.get("conf"))
        if lv == "high":
            hi += 1
        elif lv == "medium":
            med += 1
        elif lv == "low":
            low += 1
            if c.get("chk") == "unmatched":
                nf += 1
    if not (hi + med + low):
        return ""
    s = "Confidence: %d high, %d medium, %d low" % (hi, med, low)
    if nf:
        s += " (%d could not be confirmed online)" % nf
    return s + ". "


def apply_check(d, n, ok, fix, mark_unmatched=False):
    """Update one line after its words were compared with published / pasted lyrics.
    n = words in the line, ok = words that matched as heard, fix = words replaced by the lyric."""
    conf = d.get("conf")
    if n and ok + fix == n:
        if fix:
            d["chk"] = "corrected"
            d["conf"] = max(conf if conf is not None else 0, CONF_HIGH)
        else:
            d["chk"] = "verified"
            d["conf"] = 100
    elif ok + fix > 0:
        d["chk"] = "partial"
    elif mark_unmatched:
        d["chk"] = "unmatched"
    if d.get("conf") is not None:
        d["level"] = conf_level(d["conf"])


# ----------------------------------------------------------------------------
# Pasted full lyrics: double-check / correct what the model heard
# ----------------------------------------------------------------------------
def _wnorm(w):
    return re.sub(r"[\W_]+", "", w.casefold())


def lyric_words(text):
    """The pasted lyrics as [(normalised, display word)]. [Chorus]-style tags are ignored."""
    text = re.sub(r"\[[^\]]*\]", " ", text or "")
    out = []
    for t in text.split():
        core = re.sub(r"^[^\w']+|[^\w']+$", "", t)
        n = _wnorm(core)
        if n:
            out.append((n, core))
    return out


def lyric_sheets(text):
    """Pasted lyrics split into one word list per song.

    Several songs can be pasted one after another, separated by a line of ===== (or -----).
    Each item is [(normalised, display word)]. Songs with no words are dropped.
    """
    parts = re.split(r"(?m)^[ \t]*(?:={3,}|-{3,})[ \t]*$", text or "")
    return [lw for lw in (lyric_words(p) for p in parts) if lw]


def _align_region(hn, ln):
    """Match the heard words `hn` to the best matching region of ONE song's words `ln`.

    The video often uses only a short middle section of a song, so first locate that region
    (using the strongest exact anchor), then align inside it. Returns {heard index: lyric index}.
    """
    import difflib
    ratio = lambda a, b: difflib.SequenceMatcher(None, a, b).ratio()
    probe = difflib.SequenceMatcher(None, hn, ln, autojunk=False)
    blocks = [b for b in probe.get_matching_blocks() if b.size]
    if blocks:
        anchor = max(blocks, key=lambda b: b.size)
        lo = max(0, anchor.b - anchor.a - max(8, len(hn) // 8))
        hi = min(len(ln), lo + len(hn) + max(16, len(hn) // 3))
        lo = max(0, hi - (len(hn) + max(16, len(hn) // 3)))
        ref_start, ref_end = lo, hi
    else:
        width = min(len(ln), len(hn) + max(16, len(hn) // 3))
        if len(ln) <= width:
            ref_start, ref_end = 0, len(ln)
        else:
            step = max(1, width // 5)
            candidates = list(range(0, max(1, len(ln) - width + 1), step))
            candidates.append(len(ln) - width)
            best = (-1.0, 0)
            for pos in candidates:
                score = difflib.SequenceMatcher(None, hn, ln[pos:pos + width], autojunk=False).ratio()
                if score > best[0]:
                    best = (score, pos)
            ref_start, ref_end = best[1], best[1] + width

    local = ln[ref_start:ref_end]
    sm = difflib.SequenceMatcher(None, hn, local, autojunk=False)
    out = {}
    for tag, i1, i2, j1, j2 in sm.get_opcodes():
        pairs = []
        if tag == "equal":
            pairs = [(i1 + k, ref_start + j1 + k) for k in range(i2 - i1)]
        elif tag == "replace":
            if i2 - i1 == j2 - j1:
                pairs = [(i1 + k, ref_start + j1 + k) for k in range(i2 - i1)
                         if ratio(hn[i1 + k], ln[ref_start + j1 + k]) >= 0.3]
            else:
                j = j1
                for i in range(i1, i2):
                    best = max(((ratio(hn[i], ln[ref_start + k]), k)
                                for k in range(j, min(j + 3, j2))), default=None)
                    if best and best[0] >= 0.5:
                        pairs.append((i, ref_start + best[1]))
                        j = best[1] + 1
        for i, j in pairs:
            out[i] = j
    return out


def lyric_match(heard, lyrics):
    """Correct what was heard using the full lyrics of one OR SEVERAL songs.

    A video can hold two (or more) songs, so the heard words are not matched against one
    lyric sheet as a whole. Instead every heard word is first given an owner (the song whose
    lyrics it matches best), consecutive words with the same owner form a passage, and each
    passage is then aligned only against its own song. Words that match no song are left alone.

    Returns (replacements {heard index: lyric word}, words corrected, lyric words not matched).
    """
    import difflib
    sheets = lyric_sheets(lyrics)
    hn = [_wnorm(h) for h in heard]
    total = sum(len(s) for s in sheets)
    N = len(hn)
    if not sheets or not N:
        return {}, 0, total
    lns = [[n for n, _ in s] for s in sheets]
    anchor_min = 3 if N >= 12 else 2

    # 1. which song does each heard word belong to? (longest exact run wins)
    owner, best = [None] * N, [0] * N
    cover = [0] * len(sheets)
    for k, ln in enumerate(lns):
        sm = difflib.SequenceMatcher(None, hn, ln, autojunk=False)
        for b in sm.get_matching_blocks():
            if b.size < anchor_min:
                continue
            cover[k] += b.size
            for i in range(b.a, b.a + b.size):
                if b.size > best[i]:
                    best[i], owner[i] = b.size, k
    keep = [c >= max(anchor_min, 0.04 * N) for c in cover]   # ignore songs that barely appear
    owner = [o if (o is not None and keep[o]) else None for o in owner]

    if all(o is None for o in owner):
        if len(sheets) != 1:
            return {}, 0, total
        owner = [0] * N      # one song and no clear anchor: old behaviour (fuzzy whole-excerpt match)

    # 2. words between two anchors of the same song belong to it (short gaps = misheard words);
    #    at a song change or at the edges each side only claims a few words.
    GAP, CAP = 12, 5
    i = 0
    while i < N:
        if owner[i] is not None:
            i += 1
            continue
        j = i
        while j < N and owner[j] is None:
            j += 1
        left = owner[i - 1] if i > 0 else None
        right = owner[j] if j < N else None
        if left is not None and left == right and j - i <= GAP:
            for t in range(i, j):
                owner[t] = left
        else:
            if left is not None:
                for t in range(i, min(j, i + CAP)):
                    owner[t] = left
            if right is not None:
                for t in range(max(i, j - CAP), j):
                    if owner[t] is None:
                        owner[t] = right
        i = j

    # 3. align each passage with its own song only
    rep, fixed, used = {}, 0, set()
    i = 0
    while i < N:
        k = owner[i]
        if k is None:
            i += 1
            continue
        j = i
        while j < N and owner[j] == k:
            j += 1
        for li, lj in _align_region(hn[i:j], lns[k]).items():
            gi = i + li
            rep[gi] = sheets[k][lj][1]
            used.add((k, lj))
            if hn[gi] != lns[k][lj]:
                fixed += 1
        i = j
    return rep, fixed, max(0, total - len(used))


def _keep_punct(heard, lyric):
    m = re.search(r"[.,!?;:…]+$", heard)
    return lyric + (m.group(0) if m else "")


def lyrics_fix_segments(segs, lyrics):
    """Replace misheard words in the transcription with the real lyric words (timings stay).
    Returns (segments, words corrected, lyric words that found no match)."""
    flat = [(si, wi) for si, sg in enumerate(segs) for wi, _ in enumerate(sg.words or [])]
    heard = [segs[si].words[wi].word.strip() for si, wi in flat]
    rep, fixed, missed = lyric_match(heard, lyrics)
    idx = 0
    new = []
    for sg in segs:
        ws = []
        for w in (sg.words or []):
            lead = " " if w.word.startswith(" ") else ""
            p = _wp(w)
            if idx in rep:
                # a word the pasted lyrics agree with is certain; a replaced word is very likely right
                p = 1.0 if _wnorm(rep[idx]) == _wnorm(w.word) else max(p, 0.9)
            ws.append(_W(lead + _keep_punct(w.word.strip(), rep[idx]) if idx in rep else w.word, w.start, w.end, p))
            idx += 1
        new.append(_Seg(" ".join(x.word.strip() for x in ws) if ws else sg.text, sg.start, sg.end, ws))
    return new, fixed, missed


def lyrics_fix_cues(cues, lyrics, only=None):
    """Same check on lines that already exist (words keep their line and timing).
    Lines are checked in time order, whatever order they are stored in.

    only: a set of line indexes. When given, only those lines are corrected / re-scored
    (the other lines still help the matching, but are left exactly as they are)."""
    def t0(i):
        try:
            return float(cues[i].get("start", 0) or 0)
        except (TypeError, ValueError):
            return 0.0
    order = sorted(range(len(cues)), key=t0)
    toks = {i: re.split(r"(\s+)", str(cues[i].get("text", ""))) for i in order}
    flat = [(i, ti) for i in order for ti, x in enumerate(toks[i]) if x.strip()]
    heard = [toks[i][ti] for i, ti in flat]
    rep, fixed, missed = lyric_match(heard, lyrics)
    stat, fixed = {}, 0
    for k, (i, ti) in enumerate(flat):
        if only is not None and i not in only:
            continue
        s = stat.setdefault(i, [0, 0, 0])   # words, matched as heard, replaced
        s[0] += 1
        if k in rep:
            if _wnorm(rep[k]) == _wnorm(toks[i][ti]):
                s[1] += 1
            else:
                toks[i][ti] = _keep_punct(toks[i][ti], rep[k])
                s[2] += 1
                fixed += 1
    out = []
    for i, c in enumerate(cues):
        d = dict(c)
        d["text"] = "".join(toks[i])
        if i in stat:
            apply_check(d, stat[i][0], stat[i][1], stat[i][2], only is not None)
        out.append(d)
    return out, fixed, missed


# ----------------------------------------------------------------------------
# Published lyrics (LRCLIB): used to double-check the lyrics automatically
# ----------------------------------------------------------------------------
_LRC_TS = re.compile(r"^[ \t]*\[\d{1,3}:\d{2}(?:[.:]\d+)?\][ \t]?", re.M)


def lrclib_search(query, limit=12):
    """Search the LRCLIB community database. Returns a list of track dicts."""
    from urllib.parse import urlencode
    url = "https://lrclib.net/api/search?" + urlencode({"q": query})
    req = urllib.request.Request(url, headers={"User-Agent": "LyricsStudio/1.0 (local lyric comparison)",
                                               "Accept": "application/json"})
    with urllib.request.urlopen(req, timeout=12) as resp:
        data = json.loads(resp.read().decode("utf-8", "replace"))
    out = []
    for item in (data if isinstance(data, list) else [])[:limit]:
        if not isinstance(item, dict):
            continue
        out.append({
            "id": item.get("id"),
            "trackName": str(item.get("trackName") or ""),
            "artistName": str(item.get("artistName") or ""),
            "albumName": str(item.get("albumName") or ""),
            "duration": item.get("duration"),
            "plainLyrics": str(item.get("plainLyrics") or ""),
            "syncedLyrics": str(item.get("syncedLyrics") or ""),
            "instrumental": bool(item.get("instrumental", False)),
        })
    return out


def item_lyrics(item):
    """The plain lyric text of a search result (timestamps removed when only synced lyrics exist)."""
    t = (item.get("plainLyrics") or "").strip()
    if not t:
        t = _LRC_TS.sub("", item.get("syncedLyrics") or "").strip()
    return t


def _norm_title(s):
    return re.sub(r"[\W_]+", " ", (s or "").casefold()).strip()


def _name_score(title, artist, item):
    import difflib
    r = lambda a, b: difflib.SequenceMatcher(None, a, b).ratio() if a and b else 0.5
    ts = r(_norm_title(title), _norm_title(item.get("trackName")))
    as_ = r(_norm_title(artist), _norm_title(item.get("artistName")))
    if title and artist:
        return 0.65 * ts + 0.35 * as_
    return ts if title else as_ if artist else 0.5


def _coverage(hn, ln):
    """How many of the heard words sit in runs (2+ words) that also appear in these lyrics."""
    import difflib
    sm = difflib.SequenceMatcher(None, hn, ln, autojunk=False)
    return sum(b.size for b in sm.get_matching_blocks() if b.size >= 2)


def pick_online_lyrics(title, artist, hn, tries=6):
    """Search published lyrics for one song and pick the recording whose lyrics best fit the audio.
    Returns (info dict or None, reason when None)."""
    q = " ".join(x for x in (artist, title) if x).strip()
    if not q:
        return None, "no song title or artist to search for"
    results = lrclib_search(q)
    if len(results) < 3 and title and artist:
        have = {r["id"] for r in results}
        results += [r for r in lrclib_search(title) if r["id"] not in have]
    cands = []
    for it in results:
        text = item_lyrics(it)
        if text and not it.get("instrumental"):
            cands.append((_name_score(title, artist, it), it, text))
    if not cands:
        return None, "no published lyrics found"
    cands.sort(key=lambda c: -c[0])
    best = None
    for sc, it, text in cands[:tries]:
        cov = _coverage(hn, [n for n, _ in lyric_words(text)]) if hn else 0
        rank = cov * (0.4 + sc)
        if best is None or rank > best[0]:
            best = (rank, cov, sc, it, text)
    _rank, cov, sc, it, text = best
    label = '"%s" by %s' % (it["trackName"], it["artistName"])
    if hn:
        if cov < max(6, int(0.05 * len(hn))):
            return None, "the closest result (%s) shares too few words with the audio" % label
    elif sc < 0.6:
        return None, "no confident title match"
    return {"id": it["id"], "title": it["trackName"], "artist": it["artistName"],
            "album": it["albumName"], "words": cov,
            "pct": int(round(100.0 * cov / len(hn))) if hn else 0, "lyrics": text}, ""


def songs_from_name(name):
    """Guess [(title, artist)] from a file name like 'Artist - Title (Official Video).mp3'."""
    stem = re.sub(r"[\(\[][^\)\]]*[\)\]]", " ", Path(name or "").stem.replace("_", " "))
    stem = re.sub(r"\s+", " ", stem).strip(" -")
    if not stem:
        return []
    if " - " in stem:
        artist, title = stem.split(" - ", 1)
        return [(title.strip(), artist.strip())]
    return [(stem, "")]


def parse_songs(raw):
    """Songs sent by the page as JSON [{title, artist}, ...] -> [(title, artist)] (max 4)."""
    try:
        data = json.loads(raw or "[]")
    except ValueError:
        return []
    out = []
    for d in data if isinstance(data, list) else []:
        if isinstance(d, dict):
            t, a = str(d.get("title", "")).strip()[:160], str(d.get("artist", "")).strip()[:160]
            if t or a:
                out.append((t, a))
    return out[:4]


def online_sheets(songs, heard):
    """Look up published lyrics for each song and keep the ones that really match what was heard.
    Returns (list of lyric texts, report list)."""
    hn = [n for n in (_wnorm(h) for h in heard) if n]
    sheets, report, seen = [], [], set()
    for title, artist in songs:
        label = " - ".join(x for x in (artist, title) if x) or "?"
        try:
            pick, why = pick_online_lyrics(title, artist, hn)
        except (urllib.error.URLError, OSError) as e:
            report.append({"query": label, "ok": False, "why": "could not reach the online lyrics service (%s)" % str(e)[:60]})
            break   # offline: the other songs would only time out as well
        except Exception as e:
            report.append({"query": label, "ok": False, "why": "online search failed (%s)" % str(e)[:60]})
            continue
        if not pick:
            report.append({"query": label, "ok": False, "why": why})
            continue
        if pick["id"] in seen:
            report.append({"query": label, "ok": False, "why": "same recording as another song in the list"})
            continue
        seen.add(pick["id"])
        sheets.append(pick["lyrics"])
        report.append({"query": label, "ok": True, "title": pick["title"], "artist": pick["artist"],
                       "words": pick["words"], "pct": pick["pct"]})
    return sheets, report


def online_note(report):
    if not report:
        return ""
    parts = []
    for r in report:
        if r["ok"]:
            parts.append('"%s" by %s (%d%% of the heard words matched)' % (r["title"], r["artist"], r["pct"]))
        else:
            parts.append('"%s" skipped: %s' % (r["query"], r["why"]))
    return "Online lyric check: " + "; ".join(parts) + ". "


def join_sheets(*texts):
    """Several lyric sheets as one text (songs separated by =====), without repeating a song."""
    out, keys = [], set()
    for t in texts:
        for part in re.split(r"(?m)^[ \t]*(?:={3,}|-{3,})[ \t]*$", t or ""):
            words = [n for n, _ in lyric_words(part)]
            if not words:
                continue
            key = " ".join(words[:60])
            if key in keys:
                continue
            keys.add(key)
            out.append(part.strip())
    return "\n=====\n".join(out)


def audio_envelope(pcm, sr=16000, *, use_native=True):
    """Loudness in dB every 10 ms, lightly smoothed. None if the audio is too short."""
    import numpy as np
    h = int(sr * HOP)
    n = len(pcm) // h
    if n < 20:
        return None
    db = 20 * np.log10(np.sqrt(_audio_blocks(pcm, h, "power", use_native=use_native)) + 1e-6)
    return np.convolve(db, np.ones(3) / 3.0, mode="same")


def snap_onset(db, t, win=0.15, min_rise=6.0):
    """Move a start time to the sharpest rise in loudness within +-win seconds.
    Whisper's word starts are often 0.1-0.3 s off; the real onset is in the sound.
    Closer onsets are preferred, and nothing moves if there is no clear rise."""
    import numpy as np
    n = len(db)
    i0 = max(2, int(round((t - win) / HOP)))
    i1 = min(n - 5, int(round((t + win) / HOP)))
    if i1 <= i0:
        return t
    idx = np.arange(i0, i1 + 1)
    rise = db[idx + 3] - db[idx - 2]
    score = rise - 25.0 * np.abs(idx * HOP - t)
    k = int(np.argmax(score))
    if rise[k] < min_rise:
        return t
    return max(0.0, float(idx[k] * HOP) - 0.02)


def trim_tail(db, s, e, drop=15.0):
    """Whisper often stretches a word across the silence after it. Cut the end back to
    where the sound actually dies away (sustained notes stay as they are)."""
    import numpy as np
    i0, i1 = int(s / HOP), min(len(db) - 1, int(e / HOP))
    if i1 - i0 < 10:
        return e
    seg = db[i0:i1 + 1]
    ref = float(np.percentile(seg, 90))
    loud = np.nonzero(seg >= ref - drop)[0]
    if not len(loud):
        return e
    end = (i0 + int(loud[-1])) * HOP + 0.08
    return min(e, max(end, s + 0.2))


def refine_segments(segments, pcm, win=0.15):
    """Snap every word to the audio: start on the real onset, end where the sound ends."""
    db = audio_envelope(pcm)
    if db is None:
        return segments
    out, last, last_start = [], None, 0.0
    for seg in segments:
        words = []
        for w in (seg.words or []):
            s, e = float(w.start), float(w.end)
            ns = max(snap_onset(db, s, win), last_start)
            if e - ns > 0.6:
                e = trim_tail(db, ns, e)
            e = max(e, ns + 0.1)
            if last is not None and last.end > ns:
                last.end = max(last.start + 0.05, ns)
            nw = _W(w.word, ns, e, _wp(w))
            words.append(nw)
            last, last_start = nw, ns
        out.append(_Seg(seg.text, seg.start, seg.end, words))
    return out


def refine_cues(cues, pcm, win=0.15):
    """Snap the start of already-made lines (e.g. a loaded .srt) to the audio.
    Returns (cues, how many moved, average shift in seconds)."""
    db = audio_envelope(pcm)
    out = [dict(c) for c in cues]
    if db is None:
        return out, 0, 0.0
    moved, total, prev, prev_old_end = 0, 0.0, None, None
    for c in out:
        s0, e0 = float(c["start"]), float(c["end"])
        ns = snap_onset(db, s0, win)
        if prev is not None:
            ns = max(ns, prev["start"] + 0.05)
            if prev_old_end >= s0 - 0.03:      # lines that followed each other keep doing so
                prev["end"] = round(max(prev["start"] + 0.1, ns), 3)
            elif prev["end"] > ns:
                prev["end"] = round(ns, 3)
        if abs(ns - s0) > 0.004:
            moved += 1
            total += abs(ns - s0)
        c["start"] = round(ns, 3)
        c["end"] = round(max(e0, ns + 0.1), 3)
        prev, prev_old_end = c, e0
    return out, moved, (total / moved if moved else 0.0)


def transcribe(path, model_name, language, use_vocals, prompt="", pcm=None, chunk="impact", lead=0.08, snap=True,
               span=None, lyrics="", songs=None, verify=False, name=""):
    work = tempfile.mkdtemp()
    try:
        audio = path
        note = ""
        if use_vocals:
            try:
                audio = separate_vocals(path, work)
            except Exception:  # fall back to the original file
                note = "Vocal separation unavailable, used original audio. "
                audio = path
        model = get_model(model_name)
        wav = pcm if (pcm is not None and audio == path) else load_audio(audio)
        # span = (from, to) seconds: only this part of the file is transcribed (e.g. the part of a
        # full song that the video actually uses), so the rest of the song gives no extra lyrics.
        t0 = 0.0
        if span and span[1] > span[0]:
            # Clamp the requested interval to the decoded audio. Always slice when a
            # valid interval was supplied; the old conditional skipped trimming when
            # the requested end was at/beyond the file duration, leaving the full song.
            total_samples = len(wav)
            a = max(0, min(total_samples, int(float(span[0]) * 16000)))
            b = max(a, min(total_samples, int(float(span[1]) * 16000)))
            if b > a:
                wav, t0 = wav[a:b], a / 16000.0
            elif a >= total_samples:
                raise RuntimeError("The selected video interval starts after the music ends. Check the music offset and video duration.")
        auto_lang = language in ("", "auto")
        kw = dict(language=None if auto_lang else language, vad_filter=False,
                  condition_on_previous_text=False, beam_size=5, word_timestamps=True,
                  initial_prompt=prompt or None)
        try:
            # Two songs in one video may be in different languages: with auto-detect, let the
            # model re-detect the language as it goes (needs a recent faster-whisper).
            segments, info = model.transcribe(wav, multilingual=True, **kw) if auto_lang else model.transcribe(wav, **kw)
        except TypeError:
            segments, info = model.transcribe(wav, **kw)
        segs = list(segments)
        if snap:
            try:
                segs = refine_segments(segs, wav)
            except Exception as e:  # never lose the lyrics because of the sync pass
                note += "Could not snap to the audio (%s). " % str(e)[:80]
        report = []
        if lyrics and lyric_words(lyrics):
            try:
                segs, fixed, missed = lyrics_fix_segments(segs, lyrics)
                n_songs = len(lyric_sheets(lyrics))
                note += (f"Checked against {n_songs} lyric sheet{'s' if n_songs != 1 else ''}: {fixed} word(s) corrected, "
                         f"{missed} lyric word(s) had no match (outside this part of the audio, or not sung). ")
            except Exception as e:  # the plain transcription is still fine
                note += "Could not compare with the lyrics (%s). " % str(e)[:80]
        cues = build_cues(segs, mode=chunk, lead=lead)
        # The plain-text lyrics file stays in readable lines either way.
        line_mode = chunk == "line"
        lines = cues if line_mode else build_cues(segs)
        if verify:
            # Confidence rule: only lines rated Low are checked against published lyrics.
            # High lines are trusted and Medium lines are marked but not checked.
            try:
                low_c = review_set(cues)
                low_l = set() if line_mode else review_set(lines)
                if low_c or low_l:
                    heard = [w for c in sorted(lines, key=lambda c: c["start"]) for w in c["text"].split()]
                    sheets, report = online_sheets(songs or songs_from_name(name), heard)
                    note += online_note(report)
                    combined = join_sheets(lyrics, *sheets)
                    if sheets and lyric_words(combined):
                        cues, f1, _m1 = lyrics_fix_cues(cues, combined, only=low_c)
                        if line_mode:
                            lines = cues
                        elif low_l:
                            lines, _f2, _m2 = lyrics_fix_cues(lines, combined, only=low_l)
                        note += f"Online check of the Low lines: {f1} word(s) corrected. "
                    else:
                        for lst, idxs in ((cues, low_c), (lines, low_l)):
                            for i in idxs:
                                lst[i]["chk"] = "unmatched"
                else:
                    note += "No line was rated Low, so no online check was needed. "
            except Exception as e:  # the plain transcription is still fine
                note += "Online lyric check failed (%s). " % str(e)[:80]
        note += conf_summary(cues)
        for c in cues:
            c["start"] = round(float(c["start"]) + t0, 3)
            c["end"] = round(float(c["end"]) + t0, 3)
        srt = []
        for i, cue in enumerate(cues, 1):
            srt.append(f"{i}\n{fmt_ts(cue['start'])} --> {fmt_ts(cue['end'])}\n{wrap(cue['text'])}\n")
        txt = [c["text"] for c in lines]
        return "\n".join(srt), "\n".join(txt), cues, info.language, note, report
    finally:
        shutil.rmtree(work, ignore_errors=True)


# ----------------------------------------------------------------------------
# Video export (ffmpeg)
# ----------------------------------------------------------------------------
def find_ffmpeg():
    bundled = Path(__file__).resolve().parent / "runtime" / "ffmpeg.exe"
    if bundled.is_file():
        return str(bundled)
    p = shutil.which("ffmpeg")
    if p:
        return p
    try:
        import imageio_ffmpeg
        return imageio_ffmpeg.get_ffmpeg_exe()
    except Exception:
        return None


def _num(st, key, default):
    try:
        v = st.get(key, default)
        return float(default if v is None or v == "" else v)
    except (TypeError, ValueError):
        return float(default)


def _hex6(c, default="ffffff"):
    """'#RRGGBB' -> 'RRGGBB' (or the default when it is not a valid 6-digit colour)."""
    h = (c or "").lstrip("#")
    return h if len(h) == 6 else default


def _alpha(opacity):
    """Opacity 0-100 (100 = solid) -> ASS alpha 0-255 (255 = invisible)."""
    return int(round((100 - max(0, min(100, float(opacity)))) / 100 * 255))


def ass_color(hex_color, opacity):
    """'#RRGGBB' + opacity 0-100 -> ASS '&HAABBGGRR'."""
    h = _hex6(hex_color)
    return f"&H{_alpha(opacity):02X}{h[4:6]}{h[2:4]}{h[0:2]}".upper()


def ass_alpha_tag(opacity):
    """Opacity 0-100 -> ASS fill-alpha override tag, e.g. \\1a&H80&."""
    return "\\1a&H%02X&" % _alpha(opacity)


def ass_time(t):
    cs = int(round(max(0.0, t) * 100))
    h, cs = divmod(cs, 360000)
    m, cs = divmod(cs, 6000)
    s, cs = divmod(cs, 100)
    return f"{h}:{m:02}:{s:02}.{cs:02}"


def see_through(st):
    """True when the letters let the video show through them."""
    if st.get("box"):
        return False
    return _num(st, "opacity", 100) * _num(st, "fill", 100) / 100.0 < 99.5


def letter_grade(st):
    """Color / saturation / contrast / brightness of the video seen THROUGH the letters
    (only the inside of the letters, not the rest of the picture). None if unused."""
    if not see_through(st):
        return None
    g = {
        "sat": _num(st, "lsat", 100) / 100.0,
        "con": _num(st, "lcon", 100) / 100.0,
        "bri": _num(st, "lbright", 0) / 100.0,
        "tint": (st.get("ltint") or "#a855f7"),
        "amt": max(0.0, min(100.0, _num(st, "ltintAmt", 0))) / 100.0,
        "hue": max(-180.0, min(180.0, _num(st, "lhue", 0))),
        # Neon bloom: bright parts of the picture inside the letters glow in a color.
        "neon": max(0.0, min(100.0, _num(st, "lneon", 0))) / 100.0,
        "ncol": (st.get("lneonColor") or "#a78bfa"),
        "nsize": max(0.5, _num(st, "lneonSize", 8)),
        "nthr": max(5.0, min(95.0, _num(st, "lneonThresh", 55))) / 100.0,
        # how strongly big, evenly bright areas (smoke, sky, flashes) are ignored
        "nloc": max(0.0, min(100.0, _num(st, "lneonLocal", 0))) / 100.0,
        # Neon lines: the edges of the picture behind the letters become glowing lines.
        "edge": max(0.0, min(100.0, _num(st, "ledge", 0))) / 100.0,
        "ecol": (st.get("ledgeColor") or "#a78bfa"),
        "esize": max(0.5, _num(st, "ledgeSize", 6)),
        "esens": max(5.0, min(100.0, _num(st, "ledgeSens", 60))) / 100.0,
        "ekeep": max(0.0, min(100.0, _num(st, "ledgeKeep", 70))) / 100.0,
    }
    on = (abs(g["sat"] - 1) > 0.005 or abs(g["con"] - 1) > 0.005
          or abs(g["bri"]) > 0.005 or g["amt"] > 0.005
          or abs(g["hue"]) > 0.05 or g["neon"] > 0.005 or g["edge"] > 0.005)
    return g if on else None


def needs_letter_layer(st):
    """See-through letters with a glow and/or their own color grade: the picture inside
    the letters is rebuilt separately, so the glow is cut out from inside the letters
    (otherwise it tints them) and the grade only touches the letters."""
    if st.get("box") or not see_through(st):
        return False
    return _num(st, "glow", 0) > 0 or _num(st, "_kfglow", 0) > 0 or letter_grade(st) is not None


def kf_cues_have_glow(cues):
    """True when any lyric line has a keyframed glow that rises above zero."""
    for c in cues or []:
        tr = kf_clean(c.get("kf"), ("glow",)) if isinstance(c, dict) and c.get("kf") else {}
        if "glow" in tr and max(v for _t, v, _e in tr["glow"]) > 0:
            return True
    return False


def mix_hex(hex_color, other, amount):
    """Blend one '#RRGGBB' toward another ('#ffffff' = lighter)."""
    a, b = ([int(_hex6(h)[i:i + 2], 16) for i in (0, 2, 4)] for h in (hex_color, other))
    return "#%02x%02x%02x" % tuple(int(round(x + (y - x) * amount)) for x, y in zip(a, b))


def ass_parts(hex_color, opacity):
    """'#RRGGBB' + opacity 0-100 -> ('&HBBGGRR&', '&HAA&') for ASS override tags."""
    h = _hex6(hex_color)
    return f"&H{h[4:6]}{h[2:4]}{h[0:2]}&".upper(), "&H%02X&" % _alpha(opacity)


def _hexok(v):
    return isinstance(v, str) and re.fullmatch(r"#[0-9a-fA-F]{6}", v) is not None


def _split_units(text, mode):
    # Split a line into animation units. Line breaks (\N) and spaces are not units.
    out = []
    for part in re.split(r"(\\N)", text):
        if part == "\\N":
            out.append((False, part))
        elif mode == "word":
            for tok in re.split(r"(\s+)", part):
                if tok:
                    out.append((not tok.isspace(), tok))
        else:
            for ch in part:
                out.append((not ch.isspace(), ch))
    return out


def reveal_slots(unit_tokens, mode):
    """Order in which letters/words appear. 'seq' = left to right, 'random' = scrambled.
    Uses a tiny seeded shuffle that the live preview repeats exactly, so both match."""
    n = len(unit_tokens)
    slots = list(range(n))
    if mode != "random" or n < 2:
        return slots
    seed = 0
    for k, tok in enumerate(unit_tokens):
        for ch in tok:
            seed = (seed + ord(ch) * (k + 1)) & 0xFFFFFFFF
    seed = (seed + n * 7919) & 0xFFFFFFFF
    for i in range(n - 1, 0, -1):
        seed = (seed * 1664525 + 1013904223) & 0xFFFFFFFF
        j = seed % (i + 1)
        slots[i], slots[j] = slots[j], slots[i]
    return slots


def anim_text(text, dur_ms, st, targets):
    # Each letter (or word) fades in one after another, and optionally out the same way.
    # targets: {"1": "00", "3": "40"...} = the alpha each ASS channel should end up at.
    mode = st.get("anim", "none")
    if mode not in ("letter", "word") or dur_ms <= 0:
        return text
    units = _split_units(text, mode)
    n = sum(1 for u, _ in units if u)
    if n == 0:
        return text
    outro = bool(st.get("animOut"))
    fade = max(1.0, min(_num(st, "animFade", 250), dur_ms * 0.5))
    span = dur_ms * max(5.0, min(100.0, _num(st, "animSpan", 60))) / 100.0
    avail = max(0.0, dur_ms - fade)
    w = min(span, avail * (0.5 if outro else 1.0))
    step = w / (n - 1) if n > 1 else 0.0
    start_a = "".join("\\%sa&HFF&" % k for k in targets)
    end_a = "".join("\\%sa&H%s&" % (k, v) for k, v in targets.items())
    slots = reveal_slots([t for u, t in units if u], st.get("animOrder", "seq"))
    out, i = [], 0
    for is_unit, tok in units:
        if not is_unit:
            out.append(tok)
            continue
        a0 = int(round(slots[i] * step))
        a1 = int(round(slots[i] * step + fade))
        blk = "{%s\\t(%d,%d,%s)" % (start_a, a0, a1, end_a)
        if outro:
            b0 = int(round(dur_ms - fade - w + slots[i] * step))
            blk += "\\t(%d,%d,%s)" % (b0, int(round(b0 + fade)), start_a)
        out.append(blk + "}" + tok)
        i += 1
    return "".join(out)


def anim_text_window(text, dur_ms, st, targets, w0, w1):
    """anim_text for ONE slice [w0, w1] ms of the line (used when a line is cut into keyframe
    windows). The slice is its own subtitle event starting at w0, so every letter's alpha at w0 is
    set directly and only the changes that happen inside the slice are animated."""
    mode = st.get("anim", "none")
    if mode not in ("letter", "word") or dur_ms <= 0:
        return text
    units = _split_units(text, mode)
    n = sum(1 for u, _ in units if u)
    if n == 0:
        return text
    outro = bool(st.get("animOut"))
    fade = max(1.0, min(_num(st, "animFade", 250), dur_ms * 0.5))
    span = dur_ms * max(5.0, min(100.0, _num(st, "animSpan", 60))) / 100.0
    avail = max(0.0, dur_ms - fade)
    w = min(span, avail * (0.5 if outro else 1.0))
    step = w / (n - 1) if n > 1 else 0.0
    slots = reveal_slots([t for u, t in units if u], st.get("animOrder", "seq"))
    tg = {k: int(v, 16) for k, v in targets.items()}

    def alpha(f):
        return "".join("\\%sa&H%02X&" % (k, int(round(255 + f * (v - 255)))) for k, v in tg.items())

    def blk(slot):
        a0 = int(round(slot * step))
        knots = [(a0, 0.0), (int(round(slot * step + fade)), 1.0)]
        if outro:
            b0 = int(round(dur_ms - fade - w + slot * step))
            knots += [(b0, 1.0), (int(round(b0 + fade)), 0.0)]
        knots.sort(key=lambda p: p[0])

        def f_at(t):
            if t <= knots[0][0]:
                return knots[0][1]
            for (ta, fa), (tb, fb) in zip(knots, knots[1:]):
                if t < tb:
                    return fa + (fb - fa) * (t - ta) / (tb - ta) if tb > ta else fb
            return knots[-1][1]
        pts = [w0] + [k for k, _ in knots if w0 < k < w1] + [w1]
        s = alpha(f_at(w0))
        tt = ""
        for p, q in zip(pts, pts[1:]):
            fq = f_at(q)
            if q > p and abs(fq - f_at(p)) > 1e-9:
                tt += "\\t(%d,%d,%s)" % (round(p - w0), round(q - w0), alpha(fq))
        return s + tt

    blocks = [blk(slots[i]) for i in range(n)]
    if all(b == blocks[0] for b in blocks):
        return "{" + blocks[0] + "}" + "".join(tok for _u, tok in units)
    out, i = [], 0
    for is_unit, tok in units:
        if not is_unit:
            out.append(tok)
            continue
        out.append("{" + blocks[i] + "}" + tok)
        i += 1
    return "".join(out)


def ass_cs(cs):
    """Integer centiseconds -> ASS time (never negative)."""
    cs = max(0, int(cs))
    h, cs = divmod(cs, 360000)
    m, cs = divmod(cs, 6000)
    s, cs = divmod(cs, 100)
    return f"{h}:{m:02}:{s:02}.{cs:02}"


def _pos(d):
    """(x%, y%) when a style / line holds a dragged text position, else None."""
    x, y = d.get("posX"), d.get("posY")
    ok = lambda v: isinstance(v, (int, float)) and not isinstance(v, bool)
    return (x, y) if ok(x) and ok(y) else None


# ===========================================================================================
# Keyframes: ONE shared system for lyric text and added images.
# A track is a time-sorted list of (t, value, ease) tuples. t = seconds from the start of its owner
# (the line, or the image bar), ease = how to travel from this key to the NEXT one. The page's
# preview (JS "KF" module) uses exactly the same maths, so preview and export agree.
# ===========================================================================================
KF_EASES = ("linear", "in", "out", "inout", "hold")
KF_MAX_KEYS = 200
KF_PROPS = {                      # prop -> (kind, min, max)
    "x": ("num", -300.0, 400.0), "y": ("num", -300.0, 400.0),
    "scale": ("num", 0.0, 1000.0), "rot": ("num", -3600.0, 3600.0),
    "opacity": ("num", 0.0, 100.0), "blur": ("num", 0.0, 100.0), "glow": ("num", 0.0, 100.0),
    "outline": ("num", 0.0, 40.0), "spacing": ("num", -20.0, 60.0),
    "color": ("col", 0, 0), "glowColor": ("col", 0, 0),
}
KF_IMAGE_PROPS = ("x", "y", "scale", "rot", "opacity", "blur", "glow")
KF_TEXT_PROPS = ("x", "y", "scale", "rot", "opacity", "blur", "glow", "color", "glowColor", "outline", "spacing")
_KF_PIECES = {"linear": 1, "hold": 1, "in": 5, "out": 5, "inout": 6}   # straight pieces used to follow a curve


def kf_clean(raw, allowed):
    """Page data -> {prop: [(t, v, ease), ...]} with only valid, sorted, in-range keys (never raises)."""
    out = {}
    if not isinstance(raw, dict):
        return out
    for prop in allowed:
        keys = raw.get(prop)
        if not isinstance(keys, list):
            continue
        kind, lo, hi = KF_PROPS[prop]
        pts = {}
        for k in keys[:KF_MAX_KEYS]:
            if not isinstance(k, dict):
                continue
            try:
                t = float(k.get("t"))
            except (TypeError, ValueError):
                continue
            if not math.isfinite(t) or t < 0:
                continue
            v = k.get("v")
            if kind == "num":
                if isinstance(v, bool) or not isinstance(v, (int, float)) or not math.isfinite(v):
                    continue
                v = max(lo, min(hi, float(v)))
            else:
                if not _hexok(v):
                    continue
                v = v.lower()
            e = k.get("e")
            pts[round(t, 4)] = (round(t, 4), v, e if e in KF_EASES else "linear")
        if pts:
            out[prop] = [pts[t] for t in sorted(pts)]
    return out


def kf_ease(e, u):
    if u <= 0.0:
        return 0.0
    if u >= 1.0:
        return 1.0
    if e == "in":
        return u * u
    if e == "out":
        return u * (2.0 - u)
    if e == "inout":
        return u * u * (3.0 - 2.0 * u)
    if e == "hold":
        return 0.0
    return u


def _kf_mix(kind, a, b, k):
    if kind == "num":
        return a + (b - a) * k
    pa = [int(a[i:i + 2], 16) for i in (1, 3, 5)]
    pb = [int(b[i:i + 2], 16) for i in (1, 3, 5)]
    return "#%02x%02x%02x" % tuple(int(round(x + (y - x) * k)) for x, y in zip(pa, pb))


def kf_val(track, t, kind="num"):
    """Value of a track at time t: holds the first/last key outside the keys, eases between them."""
    if not track:          # an empty track (e.g. from a hand-edited project file) must not crash the export
        return 0 if kind == "num" else "#000000"
    if t <= track[0][0]:
        return track[0][1]
    for i in range(len(track) - 1):
        t0, v0, e = track[i]
        t1, v1, _ = track[i + 1]
        if t < t1:
            return _kf_mix(kind, v0, v1, kf_ease(e, (t - t0) / (t1 - t0)))
    return track[-1][1]


def kf_state(tracks, t, left=False):
    """{prop: value} for every animated prop at time t (left=True: the value just BEFORE t, so a
    'hold' key that jumps at t still reports the old value for the window that ends there)."""
    tt = t - 1e-6 if left else t
    return {p: kf_val(tr, tt, KF_PROPS[p][0]) for p, tr in tracks.items()}


def kf_breaks(tracks, dur, props=None):
    """Times (0 < t < dur) where a straight-piece follower of the tracks must change slope."""
    pts = set()
    for p, tr in tracks.items():
        if props is not None and p not in props:
            continue
        for i, (t0, _v, e) in enumerate(tr):
            if 0 < t0 < dur:
                pts.add(t0)
            if i + 1 < len(tr):
                t1 = tr[i + 1][0]
                n = _KF_PIECES.get(e, 1)
                for j in range(1, n):
                    tm = t0 + (t1 - t0) * j / n
                    if 0 < tm < dur:
                        pts.add(tm)
    return pts


def _kf_num_s(x):
    s = ("%.6f" % x).rstrip("0").rstrip(".")
    return "0" if s in ("", "-0") else s


def kf_expr(track, var="t", toff=0.0):
    """ffmpeg expression for a numeric track, as a function of the time variable `var`
    (timeline seconds; toff = where the owner starts on the timeline). No commas need escaping
    as long as the caller wraps the result in single quotes."""
    n = _kf_num_s
    if len(track) == 1:
        return n(track[0][1])
    parts, close = [], 0
    t0, v0, _ = track[0]
    parts.append("if(lt(%s,%s),%s," % (var, n(t0 + toff), n(v0)))
    close += 1
    for i in range(len(track) - 1):
        ta, va, e = track[i]
        tb, vb, _ = track[i + 1]
        if tb - ta < 1e-9:
            continue
        if e == "hold" or va == vb:
            seg = n(va)
        else:
            u = "((%s-%s)/%s)" % (var, n(ta + toff), n(tb - ta))
            k = {"in": "%s*%s" % (u, u), "out": "%s*(2-%s)" % (u, u),
                 "inout": "%s*%s*(3-2*%s)" % (u, u, u)}.get(e, u)
            seg = "%s+(%s)*(%s)" % (n(va), n(vb - va), k)
        parts.append("if(lt(%s,%s),%s," % (var, n(tb + toff), seg))
        close += 1
    parts.append(n(track[-1][1]))
    return "".join(parts) + ")" * close


def build_ass(cues, st, w, h, part="all"):
    """part: 'all' (everything), 'main' (no glow), 'glow' (glow only) or 'mask'
    (plain white letter shapes, used to cut the glow out of the letters)."""
    scale = h / 1080.0
    fontsize = max(6, round(h * _num(st, "size", 6) / 100))
    box = bool(st.get("box")) and not bool(st.get("boxFull"))
    fill = _num(st, "fill", 100)
    hollow = see_through(st)
    outline_enabled = st.get("outlineOn") is not False
    outline_factor = 0.5 if hollow else 1.0
    primary = ass_color(st.get("color", "#ffffff"), _num(st, "opacity", 100))
    # Text, outline, shadow and glow each have their own opacity.
    text_op = _num(st, "opacity", 100)
    outline_c = ass_color(st.get("outlineColor", "#000000"), _num(st, "outlineOpacity", 100))
    box_c = ass_color(st.get("boxColor", "#000000"), _num(st, "boxOpacity", 50))
    shadow_c = ass_color("#000000", _num(st, "shadowOpacity", 60))
    if box:
        border_style = 3
        outline_w = max(1.0, round(h * max(0.5, min(8.0, _num(st, "boxPad", 1.2))) / 100.0, 1))
        shadow_w = 0
        outline_c = box_c
        back_c = box_c
    else:
        border_style = 1
        outline_w = round(_num(st, "outline", 2) * scale * outline_factor, 2) if outline_enabled else 0.0
        shadow_w = round(_num(st, "shadow", 0) * scale, 2)
        back_c = shadow_c
    # With no outline there must be no ring around the letters at all. The glow's small bright
    # core hugs the letters and looks exactly like an outline, so it is left out in that case
    # and the glow is only the soft halo.
    soft_glow = (not box) and outline_w <= 0
    base = {"bottom": 0, "middle": 3, "top": 6}.get(st.get("vpos", "bottom"), 0)
    col = {"left": 1, "center": 2, "right": 3}.get(st.get("hpos", "center"), 2)
    align = base + col
    margin_v = round(h * _num(st, "margin", 6) / 100)
    margin_lr = round(w * 0.05)
    font = str(st.get("font", "Arial")).replace(",", " ")
    bold = -1 if st.get("bold") else 0
    italic = -1 if st.get("italic") else 0
    fade = int(_num(st, "fade", 0))
    tblur = _num(st, "tblur", 0) * scale
    # A hair of edge blur anti-aliases glyph and outline edges (libass draws them hard-edged),
    # which is what makes text look "crunchy" on video. Only when no blur was asked for.
    # (removed: the export no longer adds a hidden blur, so the text edges match the preview)
    offset = _num(st, "offset", 0)
    upper = bool(st.get("upper"))
    # Glow: a blurred, colored copy of the text drawn underneath the real text.
    glow = 0 if box else _num(st, "glow", 0)
    glow_hex = st.get("glowColor", "#ff2a2a")
    glow_op = _num(st, "glowOpacity", 75)
    glow_c = ass_color(glow_hex, glow_op)
    glow_w = round(glow * 1.2 * scale, 2)
    # Three stacked layers give a real falloff: a wide soft halo, a mid glow and a
    # small bright core (lighter than the glow color), like a neon tube.
    def layers_for(gx, gh):
        layers = [
            (gx * 1.7 * scale, gx * 3.2 * scale, glow_op * 0.50, gh),
            (gx * 0.9 * scale, gx * 1.5 * scale, glow_op * 0.80, gh),
        ]
        if not soft_glow:
            layers.append((gx * 0.35 * scale, gx * 0.55 * scale, min(100.0, glow_op * 1.15),
                           mix_hex(gh, "#ffffff", 0.45)))
        return layers

    glow_layers = layers_for(glow, glow_hex)

    pop = 0.0  # lyric text is intentionally static; ignore legacy pop-in settings
    gk = max(0.0, min(100.0, _num(st, "gint", 100))) / 100.0   # glow intensity (keyframed glow is scaled the same way)
    kf_cues = [kf_clean(c.get("kf"), KF_TEXT_PROPS) if c.get("kf") else {} for c in cues]
    kf_glow = (not box) and any(max(v for _t, v, _e in k["glow"]) > 0 for k in kf_cues if "glow" in k)

    lines = [
        "[Script Info]",
        "ScriptType: v4.00+",
        f"PlayResX: {w}",
        f"PlayResY: {h}",
        "WrapStyle: 0",
        "ScaledBorderAndShadow: yes",
        "YCbCr Matrix: " + ("TV.709" if h >= 720 else "TV.601"),
        "",
        "[V4+ Styles]",
        "Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, "
        "BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, "
        "BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding",
        f"Style: Default,{font},{fontsize},{primary},{primary},{outline_c},{back_c},"
        f"{bold},{italic},0,0,100,100,0,0,{border_style},{outline_w},{shadow_w},"
        f"{align},{margin_lr},{margin_lr},{margin_v},1",
        "",
        "[Events]",
        "Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text",
    ]
    if glow > 0 or kf_glow:
        gi = next(i for i, l in enumerate(lines) if l.startswith("Style: Default"))
        lines.insert(gi + 1,
                     f"Style: Glow,{font},{fontsize},{glow_c},{glow_c},{glow_c},&HFF000000,"
                     f"{bold},{italic},0,0,100,100,0,0,1,{glow_w},0,"
                     f"{align},{margin_lr},{margin_lr},{margin_v},1")
    anim_mode = st.get("anim", "none")
    anim_out = bool(st.get("animOut"))

    def ah(o):
        return "%02X" % _alpha(o)

    tg_mask = {"1": "00"}
    tg_ring = {"3": ah(_num(st, "outlineOpacity", 100))}
    tg_fill = {"1": ah(text_op * fill / 100.0)}
    if box:
        tg_main = {"1": ah(text_op), "3": ah(_num(st, "boxOpacity", 50)), "4": ah(_num(st, "boxOpacity", 50))}
    else:
        tg_main = {"1": ah(text_op), "3": ah(_num(st, "outlineOpacity", 100)),
                   "4": ah(_num(st, "shadowOpacity", 60))}
    starts_all = sorted(float(c["start"]) + offset for c in cues)

    def kf_cue(start, end, text, xt_rest, pp_, mvo, ov, cst, fd, fo, c_mode, c_out, kfc, glow_hex_c):
        """All subtitle events of ONE line that has keyframes. The line is cut into short slices (at
        every key, along every eased curve and where the fade ends); inside a slice libass moves /
        scales / rotates / blurs / recolours smoothly with \\move and \\t, so each slice only has to
        be right at its two ends. Opacity is a multiplier (\\fade) on top of the line's own fade."""
        out = []
        dur = end - start
        dur_ms = dur * 1000.0
        fo_eff = 0 if (c_out and c_mode in ("letter", "word") and fd > 0) else fo
        cut = {0.0, dur} | kf_breaks(kfc, dur)
        if fd > 0:
            cut.add(fd / 1000.0)
        if fo_eff > 0:
            cut.add(dur - fo_eff / 1000.0)
        cs0, cs1 = max(0, int(round(start * 100))), int(round(end * 100))
        csl = sorted({min(cs1, max(cs0, int(round((start + r) * 100)))) for r in cut} | {cs0, cs1})
        if len(csl) > 161:
            n = -(-len(csl) // 160)
            csl = csl[::n] + ([csl[-1]] if csl[::n][-1] != csl[-1] else [])
        eff_h = ov.get("hpos") if ov.get("hpos") in ("left", "center", "right") else st.get("hpos", "center")
        eff_v = ov.get("vpos") if ov.get("vpos") in ("bottom", "middle", "top") else st.get("vpos", "bottom")
        mv_eff = mvo if mvo else margin_v
        if pp_:
            ax = round(w * max(0, min(100, pp_[0])) / 100)
            ay = round(h * max(0, min(100, pp_[1])) / 100)
        else:
            ax = {"left": margin_lr, "center": w / 2.0, "right": w - margin_lr}.get(eff_h, w / 2.0)
            ay = {"top": mv_eff, "middle": h / 2.0, "bottom": h - mv_eff}.get(eff_v, h - mv_eff)

        def fmul(r):                      # the line's own fade in / out as a 0..1 multiplier
            m = 1.0
            if fd > 0:
                m = min(m, max(0.0, r) / (fd / 1000.0))
            if fo_eff > 0:
                m = min(m, max(0.0, dur - r) / (fo_eff / 1000.0))
            return max(0.0, min(1.0, m))

        def T(s, t):
            return s + ("\\t(%s)" % t if t else "")

        for ca, cb in zip(csl, csl[1:]):
            if cb <= ca:
                continue
            ra, rb = ca / 100.0 - start, cb / 100.0 - start
            sa, sb = kf_state(kfc, ra), kf_state(kfc, rb, left=True)
            D = (cb - ca) * 10
            t0, t1 = ass_cs(ca), ass_cs(cb)
            atx = lambda tg, _a=ra * 1000.0, _b=rb * 1000.0: anim_text_window(text, dur_ms, cst, tg, _a, _b)
            # where the text sits (an offset from its resting place, in % of the picture)
            if "x" in kfc or "y" in kfc:
                px0, py0 = ax + sa.get("x", 0.0) * w / 100.0, ay + sa.get("y", 0.0) * h / 100.0
                px1, py1 = ax + sb.get("x", 0.0) * w / 100.0, ay + sb.get("y", 0.0) * h / 100.0
                if abs(px0 - px1) < 0.05 and abs(py0 - py1) < 0.05:
                    pos = "\\pos(%.2f,%.2f)" % (px0, py0)
                else:
                    pos = "\\move(%.2f,%.2f,%.2f,%.2f)" % (px0, py0, px1, py1)
            else:
                pos = "\\pos(%d,%d)" % (ax, ay) if pp_ else ""
            s_, t_ = "", ""
            if "scale" in kfc:
                s_ += "\\fscx%.2f\\fscy%.2f" % (sa["scale"], sa["scale"])
                if abs(sa["scale"] - sb["scale"]) > 0.005:
                    t_ += "\\fscx%.2f\\fscy%.2f" % (sb["scale"], sb["scale"])
            if "rot" in kfc:
                s_ += "\\frz%.2f" % -sa["rot"]
                if abs(sa["rot"] - sb["rot"]) > 0.005:
                    t_ += "\\frz%.2f" % -sb["rot"]
            if "spacing" in kfc:
                s_ += "\\fsp%.2f" % (sa["spacing"] * scale)
                if abs(sa["spacing"] - sb["spacing"]) > 0.005:
                    t_ += "\\fsp%.2f" % (sb["spacing"] * scale)
            m0 = fmul(ra) * sa.get("opacity", 100.0) / 100.0
            m1 = fmul(rb) * sb.get("opacity", 100.0) / 100.0
            a0, a1 = int(round(255 * (1 - m0))), int(round(255 * (1 - m1)))
            fade_k = "\\fade(%d,%d,%d,0,%d,%d,%d)" % (a0, a1, a1, D, D + 1, D + 2) if (a0 or a1) else ""
            base_nf = pos + xt_rest + T(s_, t_)
            base = base_nf + fade_k                              # what every layer of this line shares
            # text-only extras (not for the glow layers, the glow's own plate or the cut-out mask)
            bl_s, bl_t = (("\\blur%.2f" % (sa["blur"] * scale)), ("\\blur%.2f" % (sb["blur"] * scale))) if "blur" in kfc \
                else (("\\blur%.2f" % tblur if tblur > 0 else ""), "")
            col_s = col_t = ""
            if "color" in kfc:
                col_s, col_t = "\\1c" + ass_parts(sa["color"], 100)[0], "\\1c" + ass_parts(sb["color"], 100)[0]
            out_s = out_t = ""
            if "outline" in kfc and not box and outline_enabled:
                out_s, out_t = ("\\bord%.2f" % (sa["outline"] * scale * outline_factor),
                                "\\bord%.2f" % (sb["outline"] * scale * outline_factor))
            blur_only = T(bl_s, bl_t if bl_t != bl_s else "")
            no_out = T(bl_s + col_s, (bl_t if bl_t != bl_s else "") + (col_t if col_t != col_s else ""))
            full = T(bl_s + col_s + out_s, (bl_t if bl_t != bl_s else "") + (col_t if col_t != col_s else "")
                     + (out_t if out_t != out_s else ""))
            if part == "mask":
                out.append(f"Dialogue: 0,{t0},{t1},Default,,0,0,{mvo},,"
                           f"{{{base}{blur_only}\\1c&HFFFFFF&\\1a&H00&\\bord0\\shad0}}{atx(tg_mask)}")
                continue
            if (not box) and part != "main" and (glow > 0 or "glow" in kfc):
                g0 = gk * sa["glow"] if "glow" in kfc else glow
                g1 = gk * sb["glow"] if "glow" in kfc else glow
                h0 = sa.get("glowColor", glow_hex_c)
                h1 = sb.get("glowColor", glow_hex_c)
                if g0 > 0.001 or g1 > 0.001:
                    # a glow close to zero is faded out, so its coloured fill never tints the text edges
                    ga0 = int(round(255 * (1 - m0 * min(1.0, g0 / 1.5))))
                    ga1 = int(round(255 * (1 - m1 * min(1.0, g1 / 1.5))))
                    gbase = base_nf + ("\\fade(%d,%d,%d,0,%d,%d,%d)" % (ga0, ga1, ga1, D, D + 1, D + 2) if (ga0 or ga1) else "")
                    L0, L1 = layers_for(g0, h0), layers_for(g1, h1)
                    for gl, ((b0, bl0, o0, x0), (b1, bl1, o1, x1)) in enumerate(zip(L0, L1)):
                        c0, galpha = ass_parts(x0, o0)
                        c1 = ass_parts(x1, o1)[0]
                        gt = (gbase + "\\bord%.2f\\blur%.2f\\shad0\\1c%s\\3c%s\\3a%s" % (b0, bl0, c0, c0, galpha)
                              + ("\\1a&HFF&" if hollow else "\\1a" + galpha))
                        gtt = ""
                        if abs(b0 - b1) > 0.004 or abs(bl0 - bl1) > 0.004:
                            gtt += "\\bord%.2f\\blur%.2f" % (b1, bl1)
                        if c0 != c1:
                            gtt += "\\1c%s\\3c%s" % (c1, c1)
                        tgg = {"3": ah(o0)} if hollow else {"1": ah(o0), "3": ah(o0)}
                        out.append(f"Dialogue: {gl},{t0},{t1},Glow,,0,0,{mvo},,{{{T(gt, gtt)}}}{atx(tgg)}")
            if part == "glow":
                continue
            if hollow:
                if outline_w > 0 or "outline" in kfc:
                    out.append(f"Dialogue: 3,{t0},{t1},Default,,0,0,{mvo},,{{{base}{full}\\1a&HFF&\\shad0}}{atx(tg_ring)}")
                fa = ass_alpha_tag(text_op * fill / 100.0)
                out.append(f"Dialogue: 4,{t0},{t1},Default,,0,0,{mvo},,{{{base}{no_out}\\bord0\\shad0{fa}}}{atx(tg_fill)}")
            elif box and c_mode in ("letter", "word"):
                out.append(f"Dialogue: 2,{t0},{t1},Default,,0,0,{mvo},,{{{base}{blur_only}\\1a&HFF&}}{text}")
                out.append(f"Dialogue: 3,{t0},{t1},Default,,0,0,{mvo},,"
                           f"{{{base}{no_out}\\bord0\\shad0\\3a&HFF&\\4a&HFF&}}{atx({'1': ah(text_op)})}")
            else:
                out.append(f"Dialogue: 3,{t0},{t1},Default,,0,0,{mvo},,{{{base}{full}}}{atx(tg_main)}")
        return out

    for c, kfc in zip(cues, kf_cues):
        start = float(c["start"]) + offset
        end = float(c["end"]) + offset
        if end <= 0 or end <= start:
            continue
        text = str(c["text"]).replace("\\", "").replace("{", "(").replace("}", ")")
        text = "\\N".join(p.strip() for p in text.replace("\r", "").split("\n") if p.strip())
        # This line's own look (font, size, colors, position...), if it has one.
        ov = c.get("ov") or {}
        text = lyric_layout_text(text, ov.get("lineLayout", st.get("lineLayout", "normal")))
        if not text:
            continue
        xt, mvo = "", 0
        pp_ = _pos(ov) or _pos(st)
        if pp_:   # dragged position: the anchor point (set by \an) goes exactly there
            xt += "\\pos(%d,%d)" % (round(w * max(0, min(100, pp_[0])) / 100), round(h * max(0, min(100, pp_[1])) / 100))
        pos_len = len(xt)
        c_upper, c_pop, c_layers = upper, pop, glow_layers
        cst, c_fade = dict(st), fade    # this line's own animation / fade settings
        if ov:
            fnt = ov.get("font")
            if isinstance(fnt, str) and fnt.strip():
                xt += "\\fn" + re.sub(r"[,{}\\]", " ", fnt).strip()
            if ov.get("size") not in (None, ""):
                xt += "\\fs%d" % max(6, round(h * _num(ov, "size", 6) / 100))
            if "bold" in ov:
                xt += "\\b1" if ov["bold"] else "\\b0"
            if "italic" in ov:
                xt += "\\i1" if ov["italic"] else "\\i0"
            if "upper" in ov:
                c_upper = bool(ov["upper"])
            if _hexok(ov.get("color")):
                xt += "\\1c" + ass_parts(ov["color"], 100)[0]
            if _hexok(ov.get("outlineColor")):
                xt += "\\3c" + ass_parts(ov["outlineColor"], 100)[0]
            if ov.get("vpos") in ("bottom", "middle", "top") or ov.get("hpos") in ("left", "center", "right"):
                b2 = {"bottom": 0, "middle": 3, "top": 6}.get(ov.get("vpos", st.get("vpos", "bottom")), 0)
                c2 = {"left": 1, "center": 2, "right": 3}.get(ov.get("hpos", st.get("hpos", "center")), 2)
                xt += "\\an%d" % (b2 + c2)
            if ov.get("margin") not in (None, ""):
                mvo = max(1, round(h * _num(ov, "margin", 6) / 100))
            # Ignore legacy per-line pop values so preview and export remain static.
            if glow > 0 and _hexok(ov.get("glowColor")):
                c_layers = layers_for(glow, ov["glowColor"])
            for k in ("anim", "animSpan", "animFade", "animOut"):
                if k in ov and ov[k] not in (None, ""):
                    cst[k] = ov[k]
            if ov.get("fade") not in (None, ""):
                c_fade = int(max(0.0, min(2000.0, _num(ov, "fade", fade))))
            if not box and outline_enabled and ov.get("outline") not in (None, ""):
                xt += "\\bord%.2f" % (max(0.0, _num(ov, "outline", 2)) * scale * outline_factor)
        if c_upper:
            text = text.upper()
        # Short chunks get a shorter fade so they never fade out before they are read.
        c_mode, c_out = cst.get("anim", "none"), bool(cst.get("animOut"))
        fd = int(min(c_fade, (end - start) * 1000 / 3))
        # A line that is followed right away by another one does not fade out, so the text
        # never dips between two words that are sung back to back.
        after = bisect_right(starts_all, start)
        near_end = bisect_left(starts_all, end - 0.02, lo=after)
        chained = near_end < len(starts_all) and starts_all[near_end] <= end + 0.12
        fo = 0 if chained else fd
        fad = "\\fad(%d,%d)" % (fd, fo) if (fd > 0 or fo > 0) else ""
        fade_tag = xt + fad
        if c_pop > 0:
            ps = int(round(100 - c_pop))
            fade_tag += "\\fscx%d\\fscy%d\\t(0,120,\\fscx100\\fscy100)" % (ps, ps)
        tb = "\\blur%.2f" % tblur if tblur > 0 else ""
        tag_block = "{" + fade_tag + tb + "}" if (fade_tag or tb) else ""
        if kfc:
            lines += kf_cue(start, end, text, xt[pos_len:], pp_, mvo, ov, cst, fd, fo, c_mode, c_out, kfc,
                            ov["glowColor"] if _hexok(ov.get("glowColor")) else glow_hex)
            continue
        t0, t1 = ass_time(start), ass_time(end)
        dur_ms = (end - start) * 1000.0
        if c_out and c_mode in ("letter", "word") and fd > 0 and fad:
            # letters fade out one by one, so the whole line must not fade out too
            fade_tag = fade_tag.replace(fad, "\\fad(%d,0)" % fd)
            tag_block = "{" + fade_tag + tb + "}" if (fade_tag or tb) else ""

        def atx(tg, _t=text, _d=dur_ms, _s=cst):
            return anim_text(_t, _d, _s, tg)

        if part == "mask":
            lines.append(f"Dialogue: 0,{t0},{t1},Default,,0,0,{mvo},,"
                         f"{{{fade_tag}{tb}\\1c&HFFFFFF&\\1a&H00&\\bord0\\shad0}}{atx(tg_mask)}")
            continue
        if glow > 0 and part != "main":
            # Each glow layer needs its own ASS layer number, otherwise libass sees overlapping
            # lines on the same layer and pushes them apart (the text would appear 3 times).
            for gl, (g_bord, g_blur, g_op, g_hex) in enumerate(c_layers):
                gcol, galpha = ass_parts(g_hex, g_op)
                gt = (fade_tag + "\\bord%.2f\\blur%.2f\\shad0\\1c%s\\3c%s\\3a%s" % (g_bord, g_blur, gcol, gcol, galpha)
                      + ("\\1a&HFF&" if hollow else "\\1a" + galpha))
                tgg = {"3": ah(g_op)} if hollow else {"1": ah(g_op), "3": ah(g_op)}
                lines.append(f"Dialogue: {gl},{t0},{t1},Glow,,0,0,{mvo},,{{{gt}}}{atx(tgg)}")
        if part == "glow":
            continue
        if hollow:
            # See-through letters: a ring (outline only) + a faint tinted fill on top,
            # so the video shows through the inside of the letters.
            if outline_w > 0:
                lines.append(f"Dialogue: 3,{t0},{t1},Default,,0,0,{mvo},,{{{fade_tag}{tb}\\1a&HFF&\\shad0}}{atx(tg_ring)}")
            fa = ass_alpha_tag(text_op * fill / 100.0)
            lines.append(f"Dialogue: 4,{t0},{t1},Default,,0,0,{mvo},,{{{fade_tag}{tb}\\bord0\\shad0{fa}}}{atx(tg_fill)}")
        elif box and c_mode in ("letter", "word"):
            # libass draws a separate box behind every differently-tagged piece of text. With one
            # tag block per word (and one for each space) the neighbouring boxes overlap and, being
            # semi-transparent, stack into dark strips. So the box is drawn ONCE behind the whole
            # line (invisible letters, no tag split) and the animated letters sit on top without
            # any box of their own.
            lines.append(f"Dialogue: 2,{t0},{t1},Default,,0,0,{mvo},,{{{xt}{fad}{tb}\\1a&HFF&}}{text}")
            no_box = "\\bord0\\shad0\\3a&HFF&\\4a&HFF&"
            lines.append(f"Dialogue: 3,{t0},{t1},Default,,0,0,{mvo},,"
                         f"{{{fade_tag}{tb}{no_box}}}{atx({'1': ah(text_op)})}")
        else:
            lines.append(f"Dialogue: 3,{t0},{t1},Default,,0,0,{mvo},,{tag_block}{atx(tg_main)}")
    # Render the adjustable white/color panel as a separate vector layer behind lyrics.
    # Libass supports ASS drawing primitives; unlike a caption box, width and height
    # are exact percentages of the output resolution. The panel is active only
    # while a lyric cue is visible and stays out of the glow/mask passes.
    if st.get("boxFull") and part in ("all", "main"):
        bw = w * max(20.0, min(100.0, _num(st, "boxWidth", 100))) / 100.0
        bh = h * max(10.0, min(100.0, _num(st, "boxHeight", 100))) / 100.0
        x0, y0 = int(round((w - bw) * .5)), int(round((h - bh) * .5))
        x1, y1 = int(round((w + bw) * .5)), int(round((h + bh) * .5))
        rgb = _hex6(st.get("boxColor", "#ffffff"))
        color_tag = "\\1c&H" + rgb[4:6] + rgb[2:4] + rgb[0:2] + "&"
        alpha_tag = ass_alpha_tag(_num(st, "boxOpacity", 100))
        for c in cues:
            start = float(c.get("start", 0)) + offset
            end = float(c.get("end", 0)) + offset
            if end <= 0 or end <= start or not str(c.get("text", "")).strip():
                continue
            f = int(min(fade, (end - start) * 1000.0 / 3.0))
            fad = f"\\fad({f},{f})" if f > 0 else ""
            vector = f"m {x0} {y0} l {x1} {y0} l {x1} {y1} l {x0} {y1}"
            tags = "\\an7\\pos(0,0)\\bord0\\shad0" + color_tag + alpha_tag + fad + "\\p1"
            lines.append(f"Dialogue: -1,{ass_time(start)},{ass_time(end)},Default,,0,0,0,,{{{tags}}}{vector}")
    return "\n".join(lines) + "\n"


def _rate(fr):
    return f"{fr.numerator}/{fr.denominator}"


@lru_cache(maxsize=128)
def _read_stream_header(ff, path, identity):
    """Retain just the input stream and duration lines, keyed by the on-disk revision."""
    result = subprocess.run([ff, "-hide_banner", "-i", path], capture_output=True,
                            encoding="utf-8", errors="replace", timeout=30, **_PROC_KW)
    lines = [line for line in result.stderr.splitlines()
             if line.lstrip().startswith(("Stream #", "Duration:"))]
    if not any("Video:" in line or "Audio:" in line for line in lines):
        raise ValueError("No media streams found")
    return "\n".join(lines)


def _stream_header(ff, path):
    path = os.path.abspath(path)
    stat = os.stat(path)
    return _read_stream_header(ff, path, (stat.st_ino, stat.st_size, stat.st_mtime_ns, stat.st_ctime_ns))


def media_info(path):
    """Return (frame rate as Fraction, has_audio) for a video file."""
    fps, has_audio = None, None
    try:
        import av
        c = av.open(path)
        try:
            vs = next((s for s in c.streams if s.type == "video"), None)
            if vs is not None:
                r = vs.average_rate or getattr(vs, "guessed_rate", None)
                if r:
                    fps = Fraction(r)
            has_audio = any(s.type == "audio" for s in c.streams)
        finally:
            c.close()
    except Exception:
        pass
    if fps is None or has_audio is None:
        ff = find_ffmpeg()
        if ff:
            try:
                err = _stream_header(ff, path)
                if fps is None:
                    m = re.search(r"(\d+(?:\.\d+)?) fps", err)
                    if m:
                        fps = Fraction(float(m.group(1)))
                if has_audio is None:
                    has_audio = "Audio:" in err
            except Exception:
                pass
    fps = Fraction(fps).limit_denominator(1001) if fps else Fraction(30)
    return fps, bool(has_audio)


# The blur shutter scales with source FPS, so a 140 FPS capture does not
# receive only a 2-frame (~14 ms) trail. Keep the buffer bounded by the
# user's Samples setting (12 maximum) to avoid huge 1080p/1440p exports.
MB_DECAY = 0.76  # consistent, bounded shutter weighting for preview and export


def mb_filter(angle, multiplier, samples):
    """A fractional shutter measured in frame intervals, with a bounded history."""
    limit = max(2, min(12, int(round(float(samples)))))
    # Strength is proportional to a shutter duration, not to a fixed number
    # of frames. At 140 FPS the same shutter spans more source frames.
    history = min(limit - 1, max(0.0, angle * multiplier / 110.0))
    count = max(2, 1 + math.ceil(history))
    weights = [MB_DECAY ** age * min(1.0, max(0.0, history - age + 1))
               for age in range(count - 1, 0, -1)] + [1.0]
    values = " ".join(f"{weight:.7f}" for weight in weights)
    return f"tmix=frames={count}:weights='{values}'"


def lyric_layout_text(text, layout):
    """Split lyric words into two/three evenly distributed, ordered rows for ASS export."""
    if layout == "normal":
        return text
    words = re.findall(r"\S+", str(text).replace(r"\N", " "))
    if not words:
        return text
    if layout == "single":
        return " ".join(words)
    rows = {"stack2": 2, "stack3": 3}.get(layout)
    if rows is None:
        return text
    rows = min(rows, len(words))
    return r"\N".join(" ".join(words[i * len(words) // rows:(i + 1) * len(words) // rows])
                        for i in range(rows))


def look_fps(st, src_fps):
    """60 fps "smooth" looks chosen in the Export tab, or None when they do not apply."""
    fl = st.get("fpsLook")
    if fl == "smooth60" and float(src_fps) < 59.5:
        return Fraction(60)
    if fl == "soft60" and float(src_fps) <= 60.5:
        return Fraction(60)
    return None


def hfr_fps(st, src_fps):
    """Target frame rate of the "High frame rate" motion look, or None when it does not apply."""
    if st.get("mbMode") != "hfr":
        return None
    t = max(24.0, min(240.0, _num(st, "hfrFps", 144)))
    if t <= float(src_fps) * 1.05:
        return None
    return Fraction(int(round(t)))


def video_filters(st, h, fps=Fraction(30), w=None):
    """Video effects, applied before images and lyrics are drawn on top."""
    scale = h / 1080.0
    f = []
    # Motion blur uses only decoded source frames in both modes. Optical-flow
    # interpolation used to add freeze/wobble artifacts on HUD-heavy, fast-cut
    # gameplay. Smooth now means a slightly wider shutter, not synthetic frames.
    angle = max(0.0, min(1080.0, _num(st, "mbAngle", 0)))
    samples = _num(st, "mbSamples", 6)
    target = hfr_fps(st, fps)
    mode = st.get("mbMode", "fast")
    if mode == "hfr" and not target:
        mode = "fast"   # the video already runs that fast: just use a light frame blend
    lk = look_fps(st, fps)
    if lk:
        f.append(f"fps={_rate(fps)}")
        if st.get("fpsLook") == "smooth60":
            # in-between frames only: sharp, 60 fps
            f.append("minterpolate=fps=60:mi_mode=mci:mc_mode=obmc:me_mode=bilat:me=hexbs:scd=fdiff")
        else:
            # make 120 fps in between, blend each pair, keep 60: the motion gets a soft, high-frame-rate feel
            f += ["minterpolate=fps=120:mi_mode=mci:mc_mode=obmc:me_mode=bilat:me=hexbs:scd=fdiff",
                  "tmix=frames=2:weights='1 1'", "fps=60"]
        if angle > 0:
            # The blend runs after conversion to 60fps. Scale the shutter's frame
            # count with the output/source FPS ratio or 30fps clips become almost
            # sharp after selecting a 60fps export look.
            f.append(mb_filter(angle, 1.0, samples))
    elif target:
        # High frame rate look: motion-estimated in-between frames lift the video to the target
        # rate (the file itself is written at that rate). The trail slider only adds a light blend.
        f += [f"fps={_rate(fps)}",
              f"minterpolate=fps={_rate(target)}:mi_mode=mci:mc_mode=obmc:me_mode=bilat:me=hexbs:scd=fdiff"]
        if angle > 0:
            f.append(mb_filter(angle, max(.65, min(2.6, float(target) / 60)), samples))
    elif angle > 0:
        # Target roughly the same shutter duration at 30, 60 and 140 FPS.
        # In particular, old two-frame mixing was almost invisible on 140 FPS gameplay.
        multiplier = max(0.65, min(2.6, float(fps) / 60.0))
        # Smooth has a slightly longer shutter and retains original frame PTS.
        # A clean source frame stays underneath in preview; in FFmpeg tmix
        # preserves frame count and does not re-sample the clip timeline.
        f.append(mb_filter(angle, multiplier * (1.18 if mode == "smooth" else 1.0), samples))
    vb = _num(st, "vblur", 0)
    if vb > 0:
        f.append(f"gblur=sigma={vb * scale:.2f}")
    br = _num(st, "bright", 0) / 100.0
    ct = _num(st, "contrast", 100) / 100.0
    sat = _num(st, "sat", 100) / 100.0
    if abs(ct - 1) > 1e-6 or abs(sat - 1) > 1e-6:
        f.append(f"eq=contrast={ct:.3f}:saturation={sat:.3f}")
    if abs(br) > 1e-6:
        # The preview uses CSS brightness(), which MULTIPLIES the picture. ffmpeg's eq=brightness ADDS an offset
        # (-30 % crushed every pixel by ~75 levels: the export came out far darker than the preview), so scale instead.
        gain = max(0.0, 1.0 + br)
        f += ["format=gbrp", f"colorchannelmixer=rr={gain:.4f}:gg={gain:.4f}:bb={gain:.4f}", "format=yuv420p"]
    boost = _num(st, "boost", 0)
    if boost > 0:
        f.append(f"vibrance=intensity={boost / 100 * 2:.3f}")
    # ---- colour tab (same maths as the preview) ----
    T = _num(st, "cTemp", 0) / 100.0
    N = _num(st, "cTint", 0) / 100.0
    sep = max(0.0, min(1.0, _num(st, "cSepia", 0) / 100.0))
    inv = max(0.0, min(1.0, _num(st, "cInvert", 0) / 100.0))
    rgb_ops = []
    if abs(T) > 1e-6 or abs(N) > 1e-6:
        rg, gg, bg = 1 + 0.25 * T + 0.15 * N, 1 - 0.2 * N, 1 - 0.25 * T + 0.15 * N
        rgb_ops.append(f"colorchannelmixer=rr={rg:.4f}:gg={gg:.4f}:bb={bg:.4f}")
    if sep > 0.005:
        m = ((.393, .769, .189), (.349, .686, .168), (.272, .534, .131))
        names = ("rr", "rg", "rb", "gr", "gg", "gb", "br", "bg", "bb")
        vals = []
        for i in range(3):
            for j in range(3):
                vals.append(f"{names[i * 3 + j]}={(1 - sep) * (1.0 if i == j else 0.0) + sep * m[i][j]:.4f}")
        rgb_ops.append("colorchannelmixer=" + ":".join(vals))
    if inv > 0.005:
        ex = f"val*{1 - 2 * inv:.4f}+{255 * inv:.3f}"
        rgb_ops.append(f"lutrgb=r='{ex}':g='{ex}':b='{ex}'")
    if rgb_ops:
        f += ["format=gbrp"] + rgb_ops + ["format=yuv420p"]
    gm = max(0.4, min(2.5, _num(st, "cGamma", 100) / 100.0))
    if abs(gm - 1) > 0.004:
        f.append(f"eq=gamma={gm:.3f}")
    hue = max(-180.0, min(180.0, _num(st, "cHue", 0)))
    if abs(hue) > 0.5:
        f.append(f"hue=h={hue:.2f}")
    gray = max(0.0, min(1.0, _num(st, "cGray", 0) / 100.0))
    if gray > 0.005:
        f.append(f"hue=s={1 - gray:.3f}")
    # ---- transform tab: flip, rotate, zoom (the frame keeps its size) ----
    if st.get("tFlipH"):
        f.append("hflip")
    if st.get("tFlipV"):
        f.append("vflip")
    rot = max(-45.0, min(45.0, _num(st, "tRot", 0)))
    zoom = max(1.0, min(3.0, _num(st, "tZoom", 100) / 100.0))
    ww = int(w) if w else int(round(h * 16 / 9))
    if abs(rot) > 0.01:
        f.append(f"rotate=a={math.radians(rot):.5f}:ow=iw:oh=ih:c=black:bilinear=1")
        if st.get("tFill", True):
            th = abs(math.radians(rot))
            zoom *= math.cos(th) + math.sin(th) * max(ww / float(h), h / float(ww))
    if zoom > 1.003:
        zw, zh = int(round(ww * zoom / 2.0)) * 2, int(round(h * zoom / 2.0)) * 2
        f.append(f"scale={zw}:{zh}:flags=bicubic,crop={ww}:{h}")
    # ---- stylize tab ----
    pl = int(max(0, min(16, _num(st, "post", 0))))
    if pl >= 2:
        f += ["format=gbrp", f"lutrgb=r='floor(val*{pl}/256)*255/{pl - 1}':g='floor(val*{pl}/256)*255/{pl - 1}':b='floor(val*{pl}/256)*255/{pl - 1}'", "format=yuv420p"]
    if st.get("duoOn"):
        d, l = _hex6(st.get("duoDark"), "1a0b3d"), _hex6(st.get("duoLight"), "f0abfc")
        c = lambda x, i: int(x[i * 2:i * 2 + 2], 16) / 255.0
        f += ["format=gbrp", "hue=s=0", "format=gbrp",
              f"curves=r='0/{c(d, 0):.3f} 1/{c(l, 0):.3f}':g='0/{c(d, 1):.3f} 1/{c(l, 1):.3f}':b='0/{c(d, 2):.3f} 1/{c(l, 2):.3f}'",
              "format=yuv420p"]
    pxs = int(max(0, min(60, _num(st, "pix", 0))))
    if pxs >= 2:
        f.append(f"scale=w='max(2,trunc(iw/{pxs}/2)*2)':h='max(2,trunc(ih/{pxs}/2)*2)':flags=area,scale={ww}:{h}:flags=neighbor")
    if st.get("edge"):
        f += ["edgedetect=mode=colormix:high=0.25:low=0.08", "format=yuv420p"]
    fl = max(0.0, min(100.0, _num(st, "flick", 0))) / 100.0
    if fl > 0.004:
        f.append(f"eq=brightness='{fl * 0.45 * 0.5:.4f}*sin(t*37)*sin(t*91+1.3)':eval=frame")
    sk = max(0.0, min(10.0, _num(st, "shake", 0))) / 100.0
    if sk > 0.0005:
        sp = max(10.0, min(100.0, _num(st, "shakeSpd", 50))) / 50.0
        f.append(f"scale={int(round(ww * (1 + 2 * sk) / 2.0)) * 2}:{int(round(h * (1 + 2 * sk) / 2.0)) * 2}:flags=bicubic")
        f.append(f"crop={ww}:{h}:x='(in_w-out_w)/2+{sk * ww:.2f}*sin(t*{47 * sp:.3f})':y='(in_h-out_h)/2+{sk * h:.2f}*sin(t*{61 * sp:.3f}+2)'")
    # ---- look tab ----
    rs = max(0.0, _num(st, "rgbs", 0)) * scale
    if rs > 0.3:
        f += ["format=gbrp", f"rgbashift=rh=-{int(round(rs))}:bh={int(round(rs))}", "format=yuv420p"]
    sh = max(0.0, min(100.0, _num(st, "sharp", 0)))
    if sh > 0.5:
        f.append(f"unsharp=lx=5:ly=5:la={sh / 50.0:.3f}")
    gr = max(0.0, min(100.0, _num(st, "grain", 0)))
    if gr > 0.5:
        f.append(f"noise=alls={gr * 0.6:.1f}:allf=t+u")
    vg = max(0.0, min(100.0, _num(st, "vig", 0)))
    if vg > 0.5:
        f.append(f"vignette=angle={math.pi / 2 - vg / 100.0 * (math.pi / 2 - math.pi / 8):.4f}")
    lb = max(0.0, min(30.0, _num(st, "lbox", 0))) / 100.0
    # Animated cinematic bars are rendered as two lightweight moving overlays
    # in burn_video. Static bars stay on this efficient drawbox path.
    local_bars = _num(st,"lboxEnd",0) > _num(st,"lboxStart",0) + 0.3
    if lb > 0.002 and not local_bars and st.get("lboxAnim", "static") not in ("in", "out", "inout"):
        f.append(f"drawbox=x=0:y=0:w=iw:h=ih*{lb:.4f}:color=black:t=fill")
        f.append(f"drawbox=x=0:y=ih*{1 - lb:.4f}:w=iw:h=ih*{lb:.4f}:color=black:t=fill")
    return f


def _cinematic_bar_graph(graph, cur, width, height, fps, duration, style):
    """Use overlay's per-frame time expression for pixel-smooth sliding bars.

    Unlike drawbox's static geometry, overlay y coordinates are evaluated every
    frame. Two solid-color inputs cost little memory and keep source FPS intact.
    """
    if not style:
        return cur
    fraction = max(0.0, min(30.0, _num(style, "lbox", 0))) / 100.0
    if fraction <= 0.002:
        return cur
    dur = max(0.1, float(duration or 0))
    mode = style.get("lboxAnim", "static")
    local_range = _num(style, "lboxEnd", 0) > _num(style, "lboxStart", 0) + 0.3
    if not local_range and mode not in ("in", "out", "inout"):
        return cur
    start = max(0.0, min(dur, _num(style, "lboxStart", 0))) if local_range else 0.0
    end = max(start + 0.3, min(dur, _num(style, "lboxEnd", dur))) if local_range else dur
    length = max(0.1, end - start)
    in_sec = min(length * 0.48, max(0.25, min(6.0, _num(style, "lboxIn", 1.5))))
    out_sec = min(length * 0.48, max(0.25, min(6.0, _num(style, "lboxOut", 1.5))))
    # Smoothstep (zero velocity at the start and end, no motion jumps).
    def ease(expr):
        p = f"clip(({expr}),0,1)"
        return f"({p}*{p}*(3-2*{p}))"
    amount = "1"
    if mode in ("in", "inout"):
        amount = ease(f"(t-{start:.4f})/{in_sec:.4f}")
    if mode in ("out", "inout"):
        out_amount = ease(f"(t-{max(0.0,end-out_sec):.4f})/{out_sec:.4f}")
        amount += f"*(1-{out_amount})"
    if local_range:
        # Zero height outside the editable cinematic effect block.
        lead = f"clip((t-{start:.4f})/0.024,0,1)"
        trail = f"clip(({end:.4f}-t)/0.024,0,1)"
        amount = f"({amount})*{lead}*{trail}"
    # Each bar starts fully outside the frame, then enters symmetrically.
    # The overlay filter evaluates 't' at every source frame.
    bar_h = max(2, int(round(height * fraction)))
    rate = _rate(fps)
    graph.append(f"color=c=black:s={int(width)}x{bar_h}:r={rate}:d={dur+1:.3f},split=2[cinT][cinB]")
    graph.append(f"[{cur}][cinT]overlay=x=0:y='-h*(1-({amount}))':eval=frame[cinTop]")
    graph.append(f"[cinTop][cinB]overlay=x=0:y='H-h*({amount})':eval=frame[cinBars]")
    return "cinBars"


def _keep_segments(cuts, duration):
    """Turn the removed ranges into the list of (start, end) pieces to keep."""
    end = duration if duration > 0 else 36000.0
    rng = []
    for c in cuts:
        a, b = max(0.0, float(c["a"])), min(end, float(c["b"]))
        if b > a:
            rng.append((a, b))
    if not rng:
        return None
    rng.sort()
    keep, pos = [], 0.0
    for a, b in rng:
        if a - pos > 0.02:
            keep.append((pos, a))
        pos = max(pos, b)
    if end - pos > 0.02:
        keep.append((pos, end))
    if not keep:
        raise RuntimeError("Every part of the video is cut out. Restore a clip in the timeline.")
    return keep


# Windows: no console windows flashing up, and ffmpeg runs a little below normal priority so the
# PC (and the editor window) stays responsive during a long export. Costs almost no speed.
_PROC_KW = {"creationflags": 0x08000000 | 0x00004000} if os.name == "nt" else {}

_NVENC = {}
_NVENC_WHY = {}


def has_nvenc(ff):
    """True if this PC's ffmpeg can really encode on an NVIDIA GPU (checked once).
    When it cannot, the reason ffmpeg gave is kept (see gpu_report) so it can be shown in the page."""
    if ff not in _NVENC:
        why = ""
        try:
            r = subprocess.run(
                [ff, "-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i",
                 "color=c=black:s=256x256:r=25:d=0.2", "-c:v", "h264_nvenc",
                 "-preset", "p6", "-tune", "hq", "-f", "null", "-"],
                capture_output=True, timeout=30, **_PROC_KW)
            _NVENC[ff] = r.returncode == 0
            if r.returncode != 0:
                why = (r.stderr or b"").decode("utf-8", "replace").strip()[-300:]
        except Exception as e:
            _NVENC[ff] = False
            why = str(e)[:300]
        _NVENC_WHY[ff] = why
    return _NVENC[ff]


_NVSESS = {}


def nvenc_sessions(ff, cap=8):
    """How many NVENC encodes this GPU + driver let run at the same time (measured once, 1..cap).

    The limit depends on the driver (3, 5 or 8 on GeForce cards), so instead of guessing, start `cap`
    real-time test encodes together and count how many are accepted."""
    if ff not in _NVSESS:
        n = 3
        if has_nvenc(ff):
            procs = []
            try:
                for _ in range(cap):
                    procs.append(subprocess.Popen(
                        [ff, "-hide_banner", "-loglevel", "error", "-nostdin", "-re", "-f", "lavfi", "-i",
                         "testsrc2=s=640x360:r=30:d=2.5", "-c:v", "h264_nvenc", "-preset", "p1", "-f", "null", "-"],
                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, **_PROC_KW))
                ok = 0
                for p in procs:
                    try:
                        if p.wait(timeout=40) == 0:
                            ok += 1
                    except subprocess.TimeoutExpired:
                        pass
                n = max(1, ok)
            except Exception:
                n = 3
            finally:
                for p in procs:
                    if p.poll() is None:
                        try:
                            p.kill()
                        except OSError:
                            pass
        _NVSESS[ff] = n
    return _NVSESS[ff]


_HWDEC = {}


def hw_decode_args(ff, path, encoder="auto"):
    """['-hwaccel', 'cuda'] when this NVIDIA GPU can decode this very file (tested once per file), else [].

    The decoder (NVDEC) is a separate part of the GPU from the encoder, and 4K / 60 fps / HEVC phone footage
    is expensive to decode on the CPU. Frames come back to normal memory, so every existing filter keeps working."""
    if encoder == "cpu" or not has_nvenc(ff):
        return []
    try:
        key = (ff, str(path), os.path.getmtime(path))
    except OSError:
        return []
    if key not in _HWDEC:
        try:
            r = subprocess.run([ff, "-hide_banner", "-loglevel", "error", "-nostdin", "-hwaccel", "cuda",
                                "-i", str(path), "-map", "0:v:0", "-frames:v", "8", "-f", "null", "-"],
                               capture_output=True, timeout=60, **_PROC_KW)
            # ffmpeg quietly falls back to the CPU when the GPU cannot decode a stream, so any message = "no".
            _HWDEC[key] = r.returncode == 0 and not (r.stderr or b"").strip()
        except Exception:
            _HWDEC[key] = False
    return ["-hwaccel", "cuda"] if _HWDEC[key] else []


def _strip_hwaccel(cmd):
    """The same ffmpeg command without the GPU-decode option (used to retry when GPU decoding fails)."""
    out, i = [], 0
    while i < len(cmd):
        if cmd[i] == "-hwaccel" and i + 1 < len(cmd):
            i += 2
            continue
        out.append(cmd[i])
        i += 1
    return out


def gpu_report():
    """What the page shows under 'Hardware acceleration' so it is clear whether the GPU is really used."""
    ff = find_ffmpeg()
    if not ff:
        return {"ffmpeg": False, "nvenc": False, "why": "ffmpeg was not found"}
    nv = has_nvenc(ff)
    return {"ffmpeg": True, "nvenc": nv, "why": _NVENC_WHY.get(ff, ""), "sessions": _NVSESS.get(ff)}


EXPORT_OPT = {"mult": 1.0, "mbps": None, "cq": None, "gop": None, "abr": "256k", "ar": None}
# mult = bitrate boost from the Export tab, mbps = fixed bitrate ceiling (platform presets),
# cq = forced CQ/CRF shift, gop = keyframe distance, abr/ar = audio bitrate / sample rate.

# Platform presets (checked October 2026 against Meta's published upload limits and creator guides).
#   mbps30 / mbps60: video bitrate ceiling at <=30 fps and at 60 fps (Mbps)
#   hard: the platform's own maximum video bitrate    max_mb: upload size limit    max_s: max length (s)
PLATFORMS = {
    "tiktok":         {"name": "TikTok", "mbps30": 12.0, "mbps60": 15.0, "hard": None, "max_mb": 287.0, "max_s": None},
    "tiktok_android": {"name": "TikTok (Android, 72 MB)", "mbps30": 12.0, "mbps60": 15.0, "hard": None, "max_mb": 72.0, "max_s": None},
    "reels":          {"name": "Instagram Reel", "mbps30": 12.0, "mbps60": 15.0, "hard": 25.0, "max_mb": 1000.0, "max_s": None},
    "story":          {"name": "Instagram Story", "mbps30": 10.0, "mbps60": 12.0, "hard": 25.0, "max_mb": 100.0, "max_s": 60.0},
}


def _cq_shift():
    """Lower CQ / CRF when more bitrate is asked for, so the encoder really uses the extra room."""
    if EXPORT_OPT.get("cq") is not None:
        return int(EXPORT_OPT["cq"])
    m = max(1.0, EXPORT_OPT.get("mult", 1.0))
    return int(round(3 * math.log2(m)))


def _audio_args():
    a = ["-c:a", "aac", "-b:a", EXPORT_OPT.get("abr") or "256k"]
    if EXPORT_OPT.get("ar"):
        a += ["-ar", str(EXPORT_OPT["ar"])]
    return a


def _gop_args(gpu):
    g = EXPORT_OPT.get("gop")
    if not g:
        return []
    return ["-g", str(int(g))] + ([] if gpu else ["-flags", "+cgop"])


def _rate_cap(quality, size):
    """(maxrate, bufsize) that stop the bitrate running away on busy / noisy / grainy footage.

    Plain constant-quality mode (CQ / CRF with no ceiling) has no upper limit, so a detailed video
    at a very low CQ can reach 100+ Mbps (about 1.7 GB for 2 minutes). These ceilings are for 1080p
    and grow with the picture size (a bit slower than the pixel count)."""
    if EXPORT_OPT.get("mbps"):
        m = float(EXPORT_OPT["mbps"])
        return f"{m:.1f}M", f"{m * 2:.1f}M"
    mbps = {"fast": 8.0, "high": 18.0, "max": 30.0}.get(quality, 12.0) * max(1.0, EXPORT_OPT.get("mult", 1.0))
    if size:
        px = max(1.0, float(size[0]) * float(size[1])) / (1920.0 * 1080.0)
        mbps *= max(0.35, min(4.0, px)) ** 0.8
    return f"{mbps:.1f}M", f"{mbps * 2:.1f}M"


def _color_tags(size):
    """Mark HD output as BT.709 / limited range, so every player decodes the colours the same way
    (untagged files are guessed, and a wrong guess looks washed out or shifted)."""
    if size and int(size[1]) >= 720:
        return ["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-color_range", "tv"]
    return []


_FILTERS = {}


def has_filter(ff, name):
    if ff not in _FILTERS:
        try:
            out = subprocess.run([ff, "-hide_banner", "-filters"], capture_output=True,
                                 encoding="utf-8", errors="replace", timeout=30, **_PROC_KW).stdout or ""
        except Exception:
            out = ""
        _FILTERS[ff] = set(re.findall(r"^\s*[TSC.]{3}\s+(\w+)\s", out, re.M))
    return name in _FILTERS[ff]


HDR_TONEMAP = ("zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=tonemap=hable:desat=0,"
               "zscale=t=bt709:m=bt709:r=tv,format=yuv420p")


def color_prefix(ff, path, height):
    """Filters that make the picture's colours right before anything is drawn on it.

    * HDR (HLG / PQ) phone footage is tone-mapped to SDR. Without this it is encoded as if it were
      SDR and looks flat and grey.
    * HD video with no colour tags gets BT.709 stamped on it, so the internal RGB conversions used by
      the glass / neon layers do not fall back to BT.601 and shift the colours."""
    try:
        err = _stream_header(ff, path)
    except Exception:
        return []
    vline = next((ln for ln in err.splitlines() if "Video:" in ln), "")
    if re.search(r"arib-std-b67|smpte2084", vline):
        if has_filter(ff, "zscale") and has_filter(ff, "tonemap"):
            return [HDR_TONEMAP]
        print("HDR video found but this ffmpeg has no zscale/tonemap filter; colours may look flat.")
        return []
    if height >= 720 and not re.search(r"bt709|bt470bg|smpte170m|bt2020|smpte240m", vline):
        return ["setparams=colorspace=bt709:color_primaries=bt709:color_trc=bt709:range=tv"]
    return []


def video_codec(ff, encoder, quality, threads=None, size=None):
    """Use NVIDIA's dedicated NVENC encoder by default when available; otherwise x264.
    The quality presets favor faster hardware encoding. CPU thread limits apply only to x264.
    `size` = (width, height) of the output; it scales the bitrate ceiling.
    Returns (ffmpeg args, label, is_gpu)."""
    maxrate, bufsize = _rate_cap(quality, size)
    if encoder != "cpu" and has_nvenc(ff):
        # NVENC presets run from p1 (fastest) through p7 (highest quality/slower).
        # Keep the default balanced instead of using p7 + a long lookahead for every export.
        settings = {
            "fast": (23, "p4", 0, False),
            "high": (19, "p5", 20, True),
            "max":  (16, "p7", 32, True),
        }
        cq, preset, lookahead, adaptive_quant = settings.get(quality, settings["high"])
        cq = max(10, cq - _cq_shift())
        args = ["-c:v", "h264_nvenc", "-preset", preset, "-tune", "hq", "-rc", "vbr",
                "-cq", str(cq), "-b:v", "0", "-maxrate", maxrate, "-bufsize", bufsize, "-bf", "3",
                "-profile:v", "high", "-pix_fmt", "yuv420p"]
        if adaptive_quant:
            args += ["-spatial-aq", "1", "-temporal-aq", "1"]
        if lookahead:
            args += ["-rc-lookahead", str(lookahead)]
        return args + _color_tags(size) + _gop_args(True), "NVIDIA GPU (NVENC)", True
    crf, preset = {"fast": (22, "veryfast"), "high": (18, "medium"), "max": (15, "slow")}.get(quality, (20, "medium"))
    crf = max(8, crf - _cq_shift())
    return (["-c:v", "libx264", "-preset", preset, "-crf", str(crf),
             "-maxrate", maxrate, "-bufsize", bufsize, "-pix_fmt", "yuv420p",
             "-profile:v", "high", "-aq-mode", "3"] + _color_tags(size) + _gop_args(False) + (["-threads", str(int(threads))] if threads else []),
            "CPU (x264)", False)


def _frame_chunks(keep, fps, n):
    """Split the kept ranges (seconds) into about n pieces, as frame-number ranges."""
    fr = float(fps)
    segs = []
    for a, b in keep:
        x, y = int(round(a * fr)), int(round(b * fr))
        if y > x:
            segs.append((x, y))
    total = sum(y - x for x, y in segs)
    if total <= 0:
        return []
    per = max(1, -(-total // n))
    out = []
    for x, y in segs:
        k = max(1, int(round((y - x) / per)))
        edges = [x + (y - x) * i // k for i in range(k + 1)]
        out += list(zip(edges[:-1], edges[1:]))
    return out


def prog_set(frac=None, stage=None):
    """Update the export progress (it only ever moves forward)."""
    if stage is not None:
        PROG["stage"] = stage
    if frac is not None:
        PROG["frac"] = min(1.0, PROG["base"] + PROG["scale"] * min(1.0, max(0.0, float(frac))))


def _deprioritize(pid):
    """Ask the OS to schedule this ffmpeg process behind everything else, so the rest of the
    computer (browser, mouse, other apps) stays responsive during a long export. This changes
    only *scheduling priority*, never what gets computed, so the output is identical either
    way -- it just means ffmpeg yields the CPU whenever something else wants it, instead of
    competing evenly. Windows gets this at process creation (see _PROC_KW); this covers
    Mac/Linux, where it has to be set on the already-running process instead."""
    if os.name != "nt":
        try:
            os.setpriority(os.PRIO_PROCESS, pid, 10)
        except Exception:
            pass


def media_size_duration(path):
    """Return (width, height, duration in seconds) of a video file (0 when unknown)."""
    w = h = 0
    dur = 0.0
    try:
        import av
        c = av.open(path)
        try:
            vs = next((x for x in c.streams if x.type == "video"), None)
            if vs is not None:
                w, h = int(vs.codec_context.width or 0), int(vs.codec_context.height or 0)
            if c.duration:
                dur = float(c.duration) / 1000000.0
        finally:
            c.close()
    except Exception:
        pass
    if not (w and h and dur):
        ff = find_ffmpeg()
        if ff:
            try:
                err = _stream_header(ff, path)
                m = re.search(r"Duration: (\d+):(\d+):(\d+(?:\.\d+)?)", err)
                if m and not dur:
                    dur = int(m.group(1)) * 3600 + int(m.group(2)) * 60 + float(m.group(3))
                m = re.search(r"Video:.*?,\s*(\d{2,5})x(\d{2,5})", err)
                if m and not (w and h):
                    w, h = int(m.group(1)), int(m.group(2))
            except Exception:
                pass
    return w, h, dur


def _clip_slows(it, slows, fr):
    """Slow-motion pieces that fall inside one clip, in the clip's own time: [(start, end, speed)] on the frame grid."""
    at, ln = float(it["at"]), float(it["b"]) - float(it["a"])
    out, prev = [], 0.0
    for sl in sorted(slows or [], key=lambda x: float(x.get("start", 0) or 0)):
        try:
            k = max(0.1, min(1.0, float(sl.get("speed", 1))))
            a = max(float(sl["start"]) - at, prev, 0.0)
            b = min(float(sl["end"]) - at, ln)
        except (KeyError, TypeError, ValueError):
            continue
        a, b = round(a * fr) / fr, round(b * fr) / fr
        if k >= 0.995 or b - a < 4.0 / fr:
            continue
        out.append((a, b, k))
        prev = b
    return out


def _slow_graph(src, segs, ln, fr, rate, tag, mode="flow"):
    """Filter lines that rebuild one clip's picture with slow-motion pieces.

    src is the label of the clip's picture (already scaled, at the project frame rate). Inside a piece the
    source is played slower and in-between frames are made with motion estimation; outside the pieces the
    clip plays normally. The clip keeps its length, so it only shows less of the source footage.
    Returns (filter lines, output label)."""
    q = 0.25 / fr
    pieces, pos_f, src_f = [], 0, 0.0
    total_f = int(round(ln * fr))

    def add(kind, n_out, k):
        nonlocal src_f
        if n_out <= 0:
            return
        n0 = int(round(src_f))
        src_f += n_out * k
        n1 = int(round(src_f))
        pieces.append((kind, n_out, n0, max(n1, n0 + 1), k))

    for a, b, k in segs:
        a_f, b_f = int(round(a * fr)), int(round(b * fr))
        add("n", a_f - pos_f, 1.0)
        add("s", b_f - a_f, k)
        pos_f = b_f
    add("n", total_f - pos_f, 1.0)
    m = len(pieces)
    lines = [f"[{src}]split={m}" + "".join(f"[{tag}s{i}]" for i in range(m))]
    for i, (kind, n_out, n0, n1, k) in enumerate(pieces):
        t0, t1 = max(0.0, n0 / fr - q), n1 / fr - q
        seq = f"[{tag}s{i}]trim=start={t0:.6f}:end={t1:.6f}"
        if kind == "n":
            seq += ",setpts=PTS-STARTPTS"
        else:
            seq += f",setpts=(PTS-STARTPTS)/{k:.5f}"
            if n1 - n0 >= 2 and mode == "blend":
                seq += f",minterpolate=fps={rate}:mi_mode=blend:scd=none"
            elif n1 - n0 >= 2 and mode != "frames":
                # smooth motion: adaptive overlapped compensation + variable-size blocks, no scene-change
                # detection (it made fast game footage hold frames, which looked like stuttering)
                seq += (f",minterpolate=fps={rate}:mi_mode=mci:mc_mode=aobmc:me_mode=bidir:me=epzs:mb_size=16"
                        f":search_param=32:vsbmc=1:scd=none")
            elif n1 - n0 >= 2:
                seq += f",fps={rate}"
            else:
                seq += f",fps={rate}"
            seq += f",tpad=stop_mode=clone:stop_duration=1,trim=end={n_out / fr - q:.6f},setpts=PTS-STARTPTS"
        lines.append(seq + f"[{tag}p{i}]")
    lines.append("".join(f"[{tag}p{i}]" for i in range(m)) + f"concat=n={m}:v=1:a=0[{tag}o]")
    return lines, f"{tag}o"


def video_layer_segments(items):
    """Flatten overlapping video positions into visible, non-overlapping timeline segments."""
    normalized = []
    boundaries = set()
    for item in items:
        at = float(item.get("at") or 0)
        source_in = float(item.get("a") or 0)
        source_out = float(item.get("b") or 0)
        start = max(0.0, at)
        stop = at + source_out - source_in
        if stop - start <= 0.02:
            continue
        normalized.append((item, start, stop))
        boundaries.update((start, stop))
    if not normalized:
        return []

    def priority(entry):
        item = entry[0]
        try:
            track = max(0.0, float(item.get("track") or 0))
        except (TypeError, ValueError):
            track = 0.0
        return track, -float(item.get("at") or 0), -int(item.get("uid") or 0)

    points = sorted(boundaries)
    # Visit clip starts once. The heap keeps the same track, start and UID tie-breaks as playback.
    pending = sorted(enumerate(normalized), key=lambda pair: pair[1][1])
    active = []
    cursor = 0
    segments = []
    for start, stop in zip(points, points[1:]):
        if stop - start <= 0.001:
            continue
        while cursor < len(pending) and pending[cursor][1][1] <= start + 1e-6:
            order, entry = pending[cursor]
            heapq.heappush(active, (priority(entry), order, entry[2], entry[0]))
            cursor += 1
        while active and active[0][2] < stop - 1e-6:
            heapq.heappop(active)
        if not active:
            continue
        item = active[0][3]
        source_in = float(item.get("a") or 0)
        source_out = float(item.get("b") or 0)
        item_at = float(item.get("at") or 0)
        local_start = start - item_at
        length = stop - start
        source_start = source_in + local_start
        original_length = source_out - source_in
        original_fi = max(0.0, min(float(item.get("fi") or 0), original_length))
        original_fo = max(0.0, min(float(item.get("fo") or 0), original_length - original_fi))
        segments.append({
            "vid": item["vid"], "a": source_start, "b": source_start + length, "at": start,
            "fi": original_fi, "fo": original_fo, "fadeOffset": local_start,
            "fadeLength": original_length,
            "partialFade": local_start > 0.001 or length < original_length - 0.001,
            "mute": bool(item.get("mute")), "_owner": item,
        })
    merged = []
    for segment in segments:
        if (merged and merged[-1]["_owner"] is segment["_owner"]
                and abs(merged[-1]["b"] - segment["a"]) < 1e-6
                and abs(merged[-1]["at"] + merged[-1]["b"] - merged[-1]["a"] - segment["at"]) < 1e-6):
            previous = merged[-1]
            previous["b"] = segment["b"]
            duration = previous["b"] - previous["a"]
            previous["partialFade"] = (previous["fadeOffset"] > 0.001
                                       or duration < previous["fadeLength"] - 0.001)
        else:
            merged.append(segment)
    return [{key: value for key, value in segment.items() if key != "_owner"} for segment in merged]


def compose_program(items, paths, size, fps, on_time=None, slows=None, slow_mode="flow", fill=False, end_at=None):
    """Lay the timeline's video clips into ONE file.

    items: [{"vid", "a", "b", "at"}] in seconds: source in-point, source out-point and where the clip
    starts on the timeline. Clips are trimmed, put in timeline order, and any empty space between them
    (or before / after the clips) becomes black picture with silence. paths: video id -> file path.
    Returns (path of the new mp4, total length in seconds)."""
    ff = find_ffmpeg()
    if not ff:
        raise RuntimeError("ffmpeg was not found. Install it with:  winget install Gyan.FFmpeg  "
                           "(then close and reopen PowerShell and restart this app).")
    items = sorted(items, key=lambda i: float(i["at"]))
    if not items:
        raise RuntimeError("There is no video on the timeline.")
    if end_at is not None:
        end_at = max(0.0, float(end_at))
    w, h = max(2, int(size[0]) // 2 * 2), max(2, int(size[1]) // 2 * 2)
    if fill:    # fill the frame (crop the overflow) instead of leaving black bars
        _fit = f"scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}"
    else:
        _fit = f"scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2"
    rate = _rate(fps)
    cmd = [ff, "-y"]
    graph, vin = [], []
    audio_of = {}
    for it in items:
        p = paths[it["vid"]]
        if p not in audio_of:
            audio_of[p] = media_info(p)[1]
    any_audio = any(audio_of.values())
    t = 0.0
    n = 0
    k = 0          # input number
    for it in items:
        a, b, at = float(it["a"]), float(it["b"]), float(it["at"])
        ln = b - a
        if ln <= 0.02:
            continue
        original_fi = max(0.0, float(it.get("fi") or 0))
        original_fo = max(0.0, float(it.get("fo") or 0))
        if it.get("partialFade") and (original_fi > 0.01 or original_fo > 0.01):
            offset = float(it.get("fadeOffset") or 0)
            fade_length = max(0.001, float(it.get("fadeLength") or ln))
            terms = []
            if original_fi > 0.01:
                terms.append(f"min(1,max(0,({offset:.6f}+T)/{original_fi:.6f}))")
            if original_fo > 0.01:
                terms.append(f"min(1,max(0,({fade_length:.6f}-{offset:.6f}-T)/{original_fo:.6f}))")
            factor = "*".join(f"({term})" for term in terms)
            vfade = (",format=gbrp,geq=r='r(X,Y)*" + factor + "':g='g(X,Y)*" + factor
                     + "':b='b(X,Y)*" + factor + "',format=yuv420p")
            afactor = factor.replace("T", "t")
            afade = f",volume='{afactor}':eval=frame"
        else:
            fi = min(original_fi, ln)
            fo = min(original_fo, ln - fi)
            vfade = (f",fade=t=in:st=0:d={fi:.3f}" if fi > 0.01 else "") + (f",fade=t=out:st={ln - fo:.3f}:d={fo:.3f}" if fo > 0.01 else "")
            afade = (f",afade=t=in:st=0:d={fi:.3f}" if fi > 0.01 else "") + (f",afade=t=out:st={ln - fo:.3f}:d={fo:.3f}" if fo > 0.01 else "")
        gap = at - t
        if gap > 0.02:
            graph.append(f"color=c=black:s={w}x{h}:r={rate}:d={gap:.3f},format=yuv420p[v{n}]")
            if any_audio:
                graph.append(f"anullsrc=r=48000:cl=stereo,atrim=duration={gap:.3f},asetpts=PTS-STARTPTS[a{n}]")
            vin.append(f"[v{n}]" + (f"[a{n}]" if any_audio else ""))
            n += 1
        p = paths[it["vid"]]
        # every clip opens its own copy of the file, seeked to its in-point (a file can be used by several clips)
        cmd += hw_decode_args(ff, p) + ["-ss", f"{a:.3f}", "-t", f"{ln:.3f}", "-i", str(p)]
        sl = _clip_slows(it, slows, float(fps))
        if sl:
            graph.append(f"[{k}:v:0]setpts=PTS-STARTPTS,{_fit},"
                         f"setsar=1,fps={rate}[c{n}]")
            zl, zo = _slow_graph(f"c{n}", sl, ln, float(fps), rate, f"z{n}", slow_mode)
            graph += zl
            graph.append(f"[{zo}]trim=end={ln:.3f},setpts=PTS-STARTPTS{vfade},format=yuv420p[v{n}]")
        else:
            graph.append(f"[{k}:v:0]setpts=PTS-STARTPTS,{_fit},"
                         f"setsar=1,fps={rate},"
                         f"trim=end={ln:.3f},setpts=PTS-STARTPTS{vfade},format=yuv420p[v{n}]")
        if any_audio:
            if audio_of[p] and not it.get("mute"):
                graph.append(f"[{k}:a:0]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,"
                             f"apad,atrim=end={ln:.3f},asetpts=PTS-STARTPTS{afade}[a{n}]")
            else:
                graph.append(f"anullsrc=r=48000:cl=stereo,atrim=duration={ln:.3f},asetpts=PTS-STARTPTS[a{n}]")
        vin.append(f"[v{n}]" + (f"[a{n}]" if any_audio else ""))
        n += 1
        k += 1
        t = at + ln
    if not vin:
        raise RuntimeError("There is no video on the timeline.")
    if end_at is not None and end_at > t + 0.02:
        gap = end_at - t
        graph.append(f"color=c=black:s={w}x{h}:r={rate}:d={gap:.3f},format=yuv420p[v{n}]")
        if any_audio:
            graph.append(f"anullsrc=r=48000:cl=stereo,atrim=duration={gap:.3f},asetpts=PTS-STARTPTS[a{n}]")
        vin.append(f"[v{n}]" + (f"[a{n}]" if any_audio else ""))
        n += 1
        t = end_at
    graph.append("".join(vin) + f"concat=n={n}:v=1:a={1 if any_audio else 0}[vo]" + ("[ao]" if any_audio else ""))
    fd, out = tempfile.mkstemp(suffix=".mp4")
    os.close(fd)
    cmd += ["-filter_complex", ";".join(graph), "-map", "[vo]"] + (["-map", "[ao]"] if any_audio else [])
    # This file is only a stepping stone (the real export re-encodes it), so make it quickly: on the GPU's
    # encoder when there is one (it used to be a full x264 pass on the CPU), otherwise x264 veryfast.
    gpu_mid = has_nvenc(ff)

    def _mid_codec(gpu):
        if gpu:
            return ["-c:v", "h264_nvenc", "-preset", "p4", "-tune", "hq", "-rc", "vbr", "-cq", "14",
                    "-b:v", "0", "-maxrate", "120M", "-bufsize", "240M", "-profile:v", "high",
                    "-pix_fmt", "yuv420p", "-g", "60"]
        return ["-c:v", "libx264", "-preset", "veryfast", "-crf", "14", "-pix_fmt", "yuv420p"]

    tail = (["-c:a", "aac", "-b:a", "256k"] if any_audio else []) + ["-movflags", "+faststart", out]
    res = run_ff(cmd + _mid_codec(gpu_mid) + tail, None, on_time)
    if res.returncode != 0 and gpu_mid and not EXPORT_STOP.is_set():
        # GPU decode / encode refused (busy GPU, old driver...): do the same job on the CPU.
        res = run_ff(_strip_hwaccel(cmd) + _mid_codec(False) + tail, None, on_time)
    if res.returncode != 0:
        try:
            os.unlink(out)
        except OSError:
            pass
        if EXPORT_STOP.is_set():
            raise RuntimeError("Export cancelled.")
        raise RuntimeError("Could not put the videos together: " + (res.stderr or "")[-400:])
    return out, t


def run_ff(cmd, cwd=None, on_time=None, stop=None, *, export_cancel=True):
    """Run FFmpeg while monitoring both the app-wide cancel signal and an optional worker stop.

    Separate reader threads prevent a full stdout/stderr pipe from blocking FFmpeg, while the
    main thread polls the cancel event even if FFmpeg is busy in a heavy filter and not reporting
    progress. This is important for motion-blur / multi-piece renders.
    """
    def cancelled():
        return (export_cancel and EXPORT_STOP.is_set()) or (stop is not None and stop.is_set())

    if cancelled():
        return subprocess.CompletedProcess(cmd, 255, "", "Cancelled.")
    full = [cmd[0], "-hide_banner", "-loglevel", "error", "-nostdin", "-nostats",
            "-progress", "pipe:1"] + list(cmd[1:])
    p = subprocess.Popen(full, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                         encoding="utf-8", errors="replace", **_PROC_KW)
    _deprioritize(p.pid)
    err = deque(maxlen=80)
    outq = queue.Queue()

    def drain_err():
        try:
            for ln in p.stderr:
                err.append(ln)
        except (ValueError, OSError):
            pass

    def drain_out():
        try:
            for ln in p.stdout:
                outq.put(ln)
        except (ValueError, OSError):
            pass
        finally:
            outq.put(None)

    err_thread = threading.Thread(target=drain_err, daemon=True)
    out_thread = threading.Thread(target=drain_out, daemon=True)
    err_thread.start()
    out_thread.start()
    out_done = False
    killed = False
    while not out_done or p.poll() is None:
        if cancelled() and p.poll() is None:
            try:
                p.kill()
            except OSError:
                pass
            killed = True
        try:
            line = outq.get(timeout=0.1)
        except queue.Empty:
            continue
        if line is None:
            out_done = True
            continue
        if on_time and line.startswith("out_time_us="):
            try:
                on_time(int(line.split("=", 1)[1]) / 1e6)
            except (ValueError, TypeError):
                pass
    p.wait()
    err_thread.join(timeout=2)
    out_thread.join(timeout=2)
    if cancelled():
        return subprocess.CompletedProcess(full, 255, "", "Cancelled.")
    return subprocess.CompletedProcess(full, p.returncode, "", "".join(err)[-4000:])


HIGHLIGHT_RATE = 8
HIGHLIGHT_JOB = None
_highlight_lock = threading.Lock()


def _highlight_motion(path, a, b, update, stop, threads):
    """Small, timestamped FFmpeg scene-change samples in clip-local seconds."""
    ff = find_ffmpeg()
    if not ff:
        raise RuntimeError("FFmpeg is unavailable. Reinstall Sl-Envy to restore visual analysis.")
    source = Path(path).resolve()
    stat = source.stat()
    settings = ("scdet-v1", ff, HIGHLIGHT_RATE, a, b)
    key = hashlib.sha256(repr((str(source), stat.st_mtime_ns, stat.st_size, settings)).encode()).hexdigest()
    cache = _cache_dir("highlights") / (key + ".json")
    try:
        values = json.loads(cache.read_text(encoding="utf-8"))
        if values:
            _touch(cache)
            update(1)
            return values
    except (OSError, ValueError):
        pass
    # Bound metadata for very long media while still scanning the whole requested range.
    rate = min(HIGHLIGHT_RATE, 180_000 / (b - a))
    with tempfile.TemporaryDirectory(prefix="lyrics_highlights_") as work:
        output = Path(work) / "motion.txt"
        args = ["-threads", str(threads), "-ss", str(a), "-t", str(b - a), "-i", str(source),
                "-map", "0:v:0", "-an", "-sn", "-dn", "-filter_threads", str(threads),
                "-vf", f"fps={rate:.8f},scale=160:-2,scdet,metadata=mode=print:file=motion.txt",
                "-f", "null", "-"]
        gpu = ["-hwaccel", "cuda"] if has_nvenc(ff) and not stop.is_set() else []
        for decode in ([gpu, []] if gpu else [[]]):
            if output.exists():
                output.unlink()
            result = run_ff([ff, *decode, *args], work, lambda t: update(min(1, t / (b - a))),
                            stop=stop, export_cancel=False)
            if stop.is_set():
                return []
            if result.returncode == 0:
                break
        if result.returncode != 0:
            raise RuntimeError("Could not read video for highlights. " + result.stderr.strip().split("\n")[-1][:220])
        values = []
        paste = re.compile(r"^frame:.*\bpts_time:(\S+)\s*\n"
                           r"lavfi\.scd\.mafd=(\S+)\s*\n"
                           r"lavfi\.scd\.score=(\S+)", re.M)
        raw = output.read_text(encoding="utf-8") if output.exists() else ""
        for time_, movement, change in paste.findall(raw):
            values.append([float(time_), max(float(movement), 1.4 * float(change))])
    if values and not stop.is_set():
        try:
            _atomic_write(cache, json.dumps(values, separators=(",", ":")).encode())
        except OSError:
            pass
    update(1)
    return values


def _highlight_scores(pcm, motion, a, b, slow, sensitivity, *, use_native=True):
    """Return [(source-anchor seconds, score)] from audio and picture on one clip's clock."""
    import numpy as np

    def normalize(signal, floor):
        low = np.median(signal)
        return np.clip((signal - low) / max(floor, np.percentile(signal, 99.9) - low), 0, 1)

    # Use a bounded time grid; integrate the existing picture-only slow sections.
    count = min(180_000, math.ceil((b - a) * HIGHLIGHT_RATE))
    if count < 2:
        return []
    t = np.arange(count) * ((b - a) / count)
    audio = np.zeros(count)
    if pcm is not None:
        hop = 16000 // HIGHLIGHT_RATE
        start = max(0, round(a * 16000))
        data = pcm[start:round(b * 16000)]
        if len(data) >= hop:
            power = _audio_blocks(data, hop, "power", use_native=use_native)
            db = 10 * np.log10(power + 1e-10)
            if np.max(db) > -55:
                levels = np.interp(t, (np.arange(len(db)) + 0.5) / HIGHLIGHT_RATE, db, right=-100)
                audio = normalize(levels, 9)
    visual = np.zeros(count)
    if motion:
        source_time = t.copy()
        for start, end, rate in slow:
            source_time -= np.clip(t - start, 0, end - start) * (1 - rate)
        sample_times, values = np.asarray(motion).T
        visual = normalize(np.interp(source_time, sample_times, values), 4)
    audio_weight = 0.55 if audio.max() >= 0.25 else 0
    visual_weight = 0.45 if visual.max() >= 0.25 else 0
    if not (audio_weight or visual_weight):
        return []
    scores = (audio_weight * audio + visual_weight * visual) / (audio_weight + visual_weight)
    cutoff = 0.85 - sensitivity * 0.0055
    candidates = np.flatnonzero(scores >= cutoff)
    kept = []
    blocked = np.zeros(count, dtype=bool)
    for idx in candidates[np.argsort(-scores[candidates], kind="stable")]:
        if blocked[idx]:
            continue
        kept.append(idx)
        lo = np.searchsorted(t, t[idx] - 2, side="right")
        hi = np.searchsorted(t, t[idx] + 2, side="left")
        blocked[lo:hi] = True
        if len(kept) == 150:
            break
    return [(round(float(a + t[i]), 3), round(float(scores[i]) * 100)) for i in sorted(kept)]


def _run_highlights(job, clips, sensitivity):
    with _idle_lock:
        IDLE["busy"] += 1
    try:
        stop = job["stop"]
        threads = max(1, min(4, (os.cpu_count() or 1) // 2))
        duration = sum(b - a for _, a, b, _ in clips)
        elapsed = 0
        markers = []
        for i, (source, a, b, slow) in enumerate(clips):
            if stop.is_set():
                break
            def update(fraction):
                job["progress"] = min(0.99, (elapsed + (b - a) * fraction) / duration)
            if not os.path.isfile(source["path"]):
                raise RuntimeError("A video is missing. Reopen the media and try again.")
            motion = _highlight_motion(source["path"], a, b, update, stop, threads)
            if stop.is_set():
                break
            markers.extend([i, t, score] for t, score in
                           _highlight_scores(source.get("pcm"), motion, a, b, slow, sensitivity))
            elapsed += b - a
        if stop.is_set():
            job.update(state="cancelled")
        else:
            job.update(progress=1, markers=sorted(markers, key=lambda m: -m[2])[:200], state="done")
    except Exception as exc:
        if job["stop"].is_set():
            job.update(state="cancelled")
        else:
            job.update(error=str(exc), state="error")
    finally:
        with _idle_lock:
            IDLE["busy"] -= 1
            IDLE["last"] = time.time()



def _ram_available():
    """Free physical memory in bytes (None if it cannot be found)."""
    try:
        import psutil
        return int(psutil.virtual_memory().available)
    except Exception:
        pass
    try:
        if os.name == "nt":
            import ctypes

            class _MS(ctypes.Structure):
                _fields_ = [("dwLength", ctypes.c_ulong), ("dwMemoryLoad", ctypes.c_ulong),
                            ("ullTotalPhys", ctypes.c_ulonglong), ("ullAvailPhys", ctypes.c_ulonglong),
                            ("ullTotalPageFile", ctypes.c_ulonglong), ("ullAvailPageFile", ctypes.c_ulonglong),
                            ("ullTotalVirtual", ctypes.c_ulonglong), ("ullAvailVirtual", ctypes.c_ulonglong),
                            ("sullAvailExtendedVirtual", ctypes.c_ulonglong)]
            m = _MS()
            m.dwLength = ctypes.sizeof(_MS)
            if ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(m)):
                return int(m.ullAvailPhys)
        else:
            with open("/proc/meminfo") as f:
                for ln in f:
                    if ln.startswith("MemAvailable:"):
                        return int(ln.split()[1]) * 1024
    except Exception:
        pass
    return None


def _worker_bytes(W, H, trail, letter, minterp):
    """Peak memory of ONE ffmpeg piece (bytes), used to decide how many to run side by side.
    Measured on 1080p exports and scaled by pixel count: plain video + lyrics ~250 bytes/pixel,
    the see-through-letters graph adds ~110, optical-flow motion blur ("smooth") adds ~320, and
    every frame the blur trail keeps adds ~1.5. (A 4K piece with smooth blur is ~7 GB!)"""
    per_px = 250 + (110 if letter else 20) + (320 if minterp else 0) + 1.5 * trail
    return int(W * H * per_px * 1.15) + (100 << 20)


_FT = {}


def _thread_args(ff, n):
    """ffmpeg options that cap the filter-graph threads (only if this ffmpeg knows them)."""
    if ff not in _FT:
        try:
            r = subprocess.run([ff, "-hide_banner", "-loglevel", "error", "-nostdin",
                                "-filter_complex_threads", "1", "-f", "lavfi", "-i",
                                "color=c=black:s=64x64:d=0.1", "-f", "null", "-"],
                               capture_output=True, timeout=30, **_PROC_KW)
            _FT[ff] = r.returncode == 0
        except Exception:
            _FT[ff] = False
    return ["-filter_complex_threads", str(int(n))] if _FT[ff] else []


GOOGLE_FONTS = ['Bebas Neue', 'Anton', 'Oswald', 'Staatliches', 'Archivo Black', 'Alfa Slab One', 'Abril Fatface', 'Bungee', 'Bungee Inline', 'Luckiest Guy', 'Lilita One', 'Titan One', 'Bowlby One', 'Fugaz One', 'Righteous', 'Russo One', 'Black Ops One', 'Bangers', 'Rubik Mono One', 'Unbounded', 'Orbitron', 'Audiowide', 'Michroma', 'Syncopate', 'Chakra Petch', 'Rajdhani', 'Teko', 'Monoton', 'Faster One', 'Major Mono Display', 'Press Start 2P', 'Silkscreen', 'VT323', 'Cinzel', 'Playfair Display', 'Cormorant Garamond', 'Special Elite', 'Creepster', 'Eater', 'Nosifer', 'Pacifico', 'Lobster', 'Dancing Script', 'Satisfy', 'Yellowtail', 'Great Vibes', 'Sacramento', 'Kaushan Script', 'Permanent Marker', 'Caveat', 'Caveat Brush', 'Shadows Into Light', 'Gloria Hallelujah', 'Rock Salt', 'Amatic SC', 'Homemade Apple', 'Montserrat', 'Poppins', 'Raleway', 'Roboto Condensed']
FONTSDIR = {}   # temporary font folder used by the export (set while an export runs)
_GUA = "Mozilla/5.0 (Linux; U; Android 4.0.3; en-us) AppleWebKit/534.30 (KHTML, like Gecko) Version/4.0 Mobile Safari/534.30"


FONT_FAILED = []   # Google fonts that could not be downloaded in the last export


def ensure_google_fonts(families):
    """Download the font files (once, kept in ~/LyricsSRT/fonts) so the export can draw the same fonts the preview shows."""
    from urllib.parse import quote_plus
    d = OUT_DIR / "fonts"
    d.mkdir(exist_ok=True)
    del FONT_FAILED[:]
    for fam in families:
        slug = re.sub(r"\W+", "_", fam).lower()
        if (d / (slug + ".ok")).exists():
            continue
        last = ""
        for attempt in (1, 2, 3):   # a flaky connection should not silently swap the font
            try:
                req = urllib.request.Request("https://fonts.googleapis.com/css2?family=" + quote_plus(fam) + "&display=swap",
                                             headers={"User-Agent": _GUA})
                css = urllib.request.urlopen(req, timeout=20).read().decode("utf-8", "replace")
                urls = [u for u in re.findall(r"url\((https://[^)]+)\)", css) if re.search(r"\.(ttf|otf)$", u)]
                if not urls:
                    raise RuntimeError("no downloadable font file")
                for n, u in enumerate(urls[:3]):
                    data = urllib.request.urlopen(urllib.request.Request(u, headers={"User-Agent": _GUA}), timeout=40).read()
                    (d / f"{slug}_{n}{Path(u).suffix}").write_bytes(data)
                (d / (slug + ".ok")).write_text("ok")
                last = ""
                break
            except Exception as e:
                last = str(e)[:80]
                if attempt < 3:
                    time.sleep(1.5 * attempt)
        if last:
            FONT_FAILED.append(fam)
            print(f"Could not download the font {fam!r} ({last}); the export will use a default font for it.")


def build_fontsdir(win_families):
    """One folder with the downloaded fonts plus the installed Windows fonts the video uses."""
    d = Path(tempfile.mkdtemp(prefix="lyrics_fonts_"))
    for f in (OUT_DIR / "fonts").glob("*"):
        if f.suffix.lower() in (".ttf", ".otf"):
            shutil.copy2(f, d / f.name)
    if os.name == "nt" and win_families:
        try:
            import winreg
            wd = Path(os.environ.get("WINDIR", r"C:\Windows")) / "Fonts"
            want = [w.lower() for w in win_families]
            for hive in (winreg.HKEY_LOCAL_MACHINE, winreg.HKEY_CURRENT_USER):
                try:
                    k = winreg.OpenKey(hive, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts")
                except OSError:
                    continue
                i = 0
                while True:
                    try:
                        name, data, _t = winreg.EnumValue(k, i)
                    except OSError:
                        break
                    i += 1
                    if any(name.lower().startswith(w) for w in want):
                        fp = Path(data) if Path(data).is_absolute() else wd / data
                        if fp.is_file():
                            try:
                                shutil.copy2(fp, d / fp.name)
                            except OSError:
                                pass
        except Exception:
            pass
    return d


def _ass_filter(filename):
    """Build an ASS filter with Windows' installed fonts available to libass."""
    font_dir = Path(FONTSDIR["dir"]) if FONTSDIR.get("dir") else Path(os.environ.get("WINDIR", r"C:\Windows")) / "Fonts"
    if not font_dir.is_dir():
        return f"ass={filename}:shaping=complex"
    # FFmpeg filtergraphs use ':' as an option separator; escape a Windows drive colon.
    font_path = str(font_dir.resolve()).replace("\\", "/").replace(":", r"\\:")
    return f"ass={filename}:shaping=complex:fontsdir={font_path}"


def _letter_graph(cur, W, H, rate, dur, shift, has_glow, grade):
    """Filter graph for see-through letters. The picture is split in two: one copy gets
    the glow, the other (optionally color-graded) is cut to the letter shapes and put
    back on top, so the glow never tints the letters and the grade only touches them.
    Everything runs in 4:4:4 so colored edges stay clean. Returns (lines, new_label)."""
    g = [f"[{cur}]format=yuv444p,split=2[ko1][ko2]"]
    base = "ko2"
    if has_glow:
        g.append(f"[ko2]{_ass_filter('glow.ass')}[kog]")
        base = "kog"
    src = "ko1"
    if grade:
        if abs(grade["sat"] - 1) > 0.005 or abs(grade["con"] - 1) > 0.005 or abs(grade["bri"]) > 0.005:
            g.append(f"[{src}]eq=saturation={grade['sat']:.3f}:contrast={grade['con']:.3f}"
                     f":brightness={grade['bri']:.3f}[kgr]")
            src = "kgr"
        if abs(grade["hue"]) > 0.05:
            g.append(f"[{src}]hue=h={grade['hue']:.2f}[khu]")
            src = "khu"
        if grade["amt"] > 0.005:
            hx = _hex6(grade["tint"], "a855f7")
            g.append(f"color=c=0x{hx}:s={W}x{H}:r={rate}:d={dur:.3f}{shift},format=yuv444p[kct]")
            g.append(f"[{src}][kct]blend=all_mode=normal:all_opacity={grade['amt']:.3f}[ktn]")
            src = "ktn"
        if grade["neon"] > 0.005:
            # Neon bloom: keep only the bright parts, blur them, color them, and add them
            # back with "screen" so highlights glow like lit neon tubes. Done in RGB so
            # the colors are exact.
            hx = _hex6(grade["ncol"], "22d3ee")
            n = grade["neon"]
            thr = 16 + grade["nthr"] * 219
            gain = 1 + n * 2.5
            sig = max(0.5, grade["nsize"] * H / 1080.0)
            loc = grade.get("nloc", 0.0)
            g.append(f"[{src}]split=2[kn1y][kn2]")
            g.append("[kn1y]format=gbrp[kn1]")
            if loc > 0.005:
                # Smoke / big bright areas: the pick-up level rises with how bright the
                # surroundings are (a heavily blurred copy of the picture), so only
                # highlights that stand out from their neighbourhood glow. A flat bright
                # area like a smoke grenade no longer floods the letters with neon.
                lw, lh = max(2, (W // 8) // 2 * 2), max(2, (H // 8) // 2 * 2)
                lsig = max(1.0, 0.05 * H / 8.0)
                g.append("[kn2]split=2[kna][knb]")
                g.append(f"[knb]scale={lw}:{lh}:flags=area,gblur=sigma={lsig:.2f},"
                         f"scale={W}:{H}:flags=bicubic[knl]")
                g.append(f"[kna][knl]blend=c0_expr='clip((A-max({thr:.1f},{1 - loc:.3f}*{thr:.1f}"
                         f"+{loc:.3f}*(B+14)))*{gain:.2f},16,235)':c1_expr=128:c2_expr=128,"
                         f"gblur=sigma={sig:.2f},format=gbrp[kbl]")
            else:
                g.append(f"[kn2]lutyuv=y='clip((val-{thr:.1f})*{gain:.2f},16,235)':u=128:v=128,"
                         f"gblur=sigma={sig:.2f},format=gbrp[kbl]")
            g.append(f"color=c=0x{hx}:s={W}x{H}:r={rate}:d={dur:.3f}{shift},format=gbrp[knc]")
            g.append("[kbl][knc]blend=all_mode=multiply[kbc]")
            g.append(f"[kn1][kbc]blend=all_mode=screen:all_opacity={min(1.0, n):.3f},"
                     "format=yuv444p[knb]")
            src = "knb"
        if grade["edge"] > 0.005:
            # Neon lines: find the edges of the picture, color them, blur a copy for the glow,
            # and add both on top of a (optionally darkened) picture. Cut to the letters later.
            # Smoothness: the edges are found on a half-size, pre-blurred copy (video noise and
            # compression blocks no longer turn into jagged, flickering dots), scaled back up
            # with a good filter and softened a little, so the lines look like drawn neon tubes.
            hx = _hex6(grade["ecol"], "22d3ee")
            core_hx = mix_hex("#" + hx, "#ffffff", 0.55).lstrip("#")
            e = grade["edge"]
            hs = H / 1080.0
            sig = max(0.5, grade["esize"] * hs)
            gain = 1 + e * 1.4   # soft lines carry more energy than 1px lines, so less gain
            keep = grade["ekeep"]
            hw, hh = max(2, (W // 4) * 2), max(2, (H // 4) * 2)
            pre = max(0.7, 1.0 * hs)
            post = max(0.7, 0.9 * hs)
            # soft threshold: weak texture fades out smoothly, real edges become continuous lines
            th = 26 + (1.0 - grade["esens"]) * 70
            ramp = 255.0 / 45.0
            g.append(f"[{src}]split=2[kea][keb]")
            g.append(f"[kea]lutyuv=y='16+(val-16)*{keep:.3f}':u='128+(val-128)*{keep:.3f}'"
                     f":v='128+(val-128)*{keep:.3f}',format=gbrp[kebase]")
            g.append(f"[keb]format=gray,scale={hw}:{hh}:flags=area,gblur=sigma={pre:.2f},"
                     f"sobel=planes=1:scale=1,lutyuv=y='clip((val-{th:.1f})*{ramp:.3f},0,255)',"
                     f"scale={W}:{H}:flags=bicubic,gblur=sigma={post:.2f},split=2[ked1][ked2]")
            # a little brightness back, since softened lines are fainter than a 1px line
            g.append("[ked1]format=gbrp,colorchannelmixer=rr=1.25:gg=1.25:bb=1.25[kec]")
            # colorchannelmixer only accepts gains up to 2, so apply the boost in several steps
            steps = max(1, int(math.ceil(math.log(max(gain, 1.01), 2))))
            f = gain ** (1.0 / steps)
            boost = ",".join([f"colorchannelmixer=rr={f:.3f}:gg={f:.3f}:bb={f:.3f}"] * steps)
            g.append(f"[ked2]gblur=sigma={sig:.2f},format=gbrp,{boost}[keg]")
            g.append(f"color=c=0x{hx}:s={W}x{H}:r={rate}:d={dur:.3f}{shift},format=gbrp[kecg]")
            g.append(f"color=c=0x{core_hx}:s={W}x{H}:r={rate}:d={dur:.3f}{shift},format=gbrp[kecc]")
            g.append("[keg][kecg]blend=all_mode=multiply[keglow]")
            g.append("[kec][kecc]blend=all_mode=multiply[kecore]")
            g.append(f"[kebase][keglow]blend=all_mode=screen:all_opacity={min(1.0, e):.3f}[kex]")
            g.append(f"[kex][kecore]blend=all_mode=screen:all_opacity={min(1.0, e * 0.9):.3f},"
                     "format=yuv444p[kee]")
            src = "kee"
    g.append(f"color=c=black:s={W}x{H}:r={rate}:d={dur:.3f}{shift},format=gbrp,"
             f"{_ass_filter('mask.ass')},format=gray[kom]")
    g.append(f"[{src}][kom]alphamerge[koa]")
    g.append(f"[{base}][koa]overlay=format=auto[kmg]")
    return g, "kmg"


def _image_look(im, W):
    """Size / rotation / opacity of an added image (never changes during the video)."""
    ch = [f"scale={max(2, int(round(W * float(im.get('size', 30)) / 100.0)))}:-1"]
    rot = float(im.get("rot", 0) or 0)
    if abs(rot) > 0.01:
        rad = math.radians(rot)
        ch.append(f"rotate={rad:.5f}:c=none:ow=rotw({rad:.5f}):oh=roth({rad:.5f})")
    op = max(0.0, min(100.0, float(im.get("opacity", 100))))
    if op < 99.9:
        ch.append(f"colorchannelmixer=aa={op / 100:.3f}")
    return ch


def adjust_filters(adjusts, h=1080):
    """The Adjust track as ffmpeg filters: colour / hue / blur limited to each adjustment's time range.

    Times are timeline seconds (the picture is already laid out on the timeline when this runs), and the
    filters are returned in track order, so overlapping adjustments stack."""
    out = []
    for a in adjusts or []:
        if not isinstance(a, dict):
            continue
        try:
            s0 = max(0.0, float(a.get("start", 0)))
            e0 = float(a.get("end", 0))
        except (TypeError, ValueError):
            continue
        if not (e0 > s0 + 0.01):
            continue
        en = f"enable='between(t,{s0:.3f},{e0:.3f})'"
        br = max(-1.0, min(1.0, _num(a, "bri", 0) / 100.0))
        ct = max(0.0, min(2.0, _num(a, "con", 100) / 100.0))
        sat = max(0.0, min(3.0, _num(a, "sat", 100) / 100.0))
        if abs(br) > 1e-6 or abs(ct - 1) > 1e-6 or abs(sat - 1) > 1e-6:
            out.append(f"eq=brightness={br:.3f}:contrast={ct:.3f}:saturation={sat:.3f}:{en}")
        hue = max(-180.0, min(180.0, _num(a, "hue", 0)))
        if abs(hue) > 1e-6:
            out.append(f"hue=h={hue:.2f}:{en}")
        bl = max(0.0, min(60.0, _num(a, "blur", 0))) * (max(1, h) / 1080.0)
        if bl > 0.01:
            out.append(f"gblur=sigma={bl:.2f}:{en}")
    return out


def _img_size(path):
    """(width, height) of an image file, read with ffmpeg (None when unknown)."""
    ff = find_ffmpeg()
    if not ff:
        return None
    try:
        r = subprocess.run([ff, "-hide_banner", "-i", str(path)], capture_output=True, timeout=20, **_PROC_KW)
        m = re.search(r"Video:.*?,\s*(\d{2,5})x(\d{2,5})", r.stderr.decode("utf-8", "replace"))
        return (int(m.group(1)), int(m.group(2))) if m else None
    except Exception:
        return None


def _image_animated(im):
    """An image needs the per-frame path when it has keyframes or a blur / glow."""
    try:
        return bool(kf_clean(im.get("kf"), KF_IMAGE_PROPS)) or float(im.get("blur", 0) or 0) > 0 \
            or float(im.get("glow", 0) or 0) > 0
    except (TypeError, ValueError):
        return False


def _add_image_anim(graph, cur, k, im, W, H, rate, shift, work):
    """One image whose position / size / rotation / opacity / blur / glow change over time.

    Position, size and rotation are ffmpeg expressions that are evaluated for every frame; blur,
    glow and opacity are filter settings that a small command table (sendcmd) changes frame by
    frame. Only the frames between the image's start and end are processed at all."""
    num, den = (int(x) for x in rate.split("/"))
    fr = num / float(den)
    gif = str(im["path"]).lower().endswith(".gif")
    s = max(0.0, float(im.get("start", 0)))
    e = max(s + 0.05, float(im.get("end", s + 5)))
    tr = kf_clean(im.get("kf"), KF_IMAGE_PROPS)
    sh = float(shift or 0.0)
    rest = {"x": float(im.get("x", 50)), "y": float(im.get("y", 50)), "scale": float(im.get("size", 30)),
            "rot": float(im.get("rot", 0) or 0), "opacity": max(0.0, min(100.0, float(im.get("opacity", 100)))),
            "blur": max(0.0, float(im.get("blur", 0) or 0)), "glow": max(0.0, float(im.get("glow", 0) or 0))}

    def val(p, t):
        return kf_val(tr[p], t - s) if p in tr else rest[p]

    def varies(p):
        return p in tr and len({v for _t, v, _e in tr[p]}) > 1
    sc_vals = [v for _t, v, _e in tr["scale"]] if "scale" in tr else [rest["scale"]]
    wmax = max(2, min(int(round(W * 4)), int(round(W * max(sc_vals) / 100.0 / 2.0)) * 2))
    f_of = lambda t: max(1e-3, W * val("scale", t) / 100.0 / wmax)
    hk = H / 1080.0
    # frame times of this image's stream (they sit on the clip's frame grid)
    n0, n1 = int(math.ceil((s - sh) * fr - 1e-6)), int(math.floor((e - sh) * fr + 1e-6))
    times = [sh + n / fr for n in range(max(0, n0), max(0, n1) + 1)][:40000]
    if not times:
        times = [s]
    sig_b = lambda t: val("blur", t) * hk / f_of(t)
    sig_g = lambda t: val("glow", t) * hk * 0.6 / f_of(t)      # one stage of the two-stage glow (page: two chained drop-shadows)
    use_blur = rest["blur"] > 0 or "blur" in tr and max(v for _t, v, _e in tr["blur"]) > 0
    use_glow = rest["glow"] > 0 or "glow" in tr and max(v for _t, v, _e in tr["glow"]) > 0
    margin = 0
    if use_blur or use_glow:
        mx = max([sig_b(t) for t in times] + [sig_g(t) * 2.0 for t in times] + [0.0])
        margin = min(400, int(math.ceil(3 * mx / 2.0)) * 2 + (2 if use_glow else 0))
    size = _img_size(im["path"])
    if size:
        cw = wmax + 2 * margin
        ch = int(round(wmax * size[1] / float(size[0]))) + 2 * margin
    rotating = "rot" in tr or abs(rest["rot"]) > 0.01
    if size and rotating:
        d = int(math.ceil(math.hypot(cw, ch) / 2.0)) * 2
        cw = ch = d
    cmds_for = []                              # (name, value fn, format)
    chain = ["format=rgba", f"scale={wmax}:-1"]
    if margin:
        chain.append(f"pad=iw+{2 * margin}:ih+{2 * margin}:{margin}:{margin}:color=black@0")
    if not gif:
        chain += ["loop=loop=-1:size=1:start=0",
                  "setpts=round(N*%d/%d/TB%s)" % (den, num, f"+{sh:.6f}/TB" if shift is not None else "")]
    chain.append(f"trim=start={s:.4f}:end={e:.4f}")
    cmd_name = f"kf_{k}_{int(round(sh * 1000))}.cmd"
    cmd_at = len(chain)                         # sendcmd goes in here once we know it is needed
    op_anim = varies("opacity")
    if op_anim or rest["opacity"] < 99.9 or ("opacity" in tr and tr["opacity"][0][1] < 99.9):
        chain.append("colorchannelmixer@o%d=aa=%.4f" % (k, val("opacity", times[0]) / 100.0))
        if op_anim:
            cmds_for.append(("colorchannelmixer@o%d aa" % k, lambda t: val("opacity", t) / 100.0))
    fd = max(0.0, float(im.get("fade", 0) or 0)) / 1000.0
    if fd > 0:
        fd = min(fd, (e - s) / 2)
        chain += [f"fade=t=in:st={s:.3f}:d={fd:.3f}:alpha=1", f"fade=t=out:st={e - fd:.3f}:d={fd:.3f}:alpha=1"]
    scale_anim = varies("scale")
    if use_blur:
        chain.append("gblur@b%d=sigma=%.4f" % (k, max(1e-4, sig_b(times[0]))))
        if varies("blur") or (scale_anim and max([sig_b(t) for t in times]) > 0):
            cmds_for.append(("gblur@b%d sigma" % k, lambda t: max(1e-4, sig_b(t))))
    label = f"ai{k}"
    if use_glow:
        gc = str(im.get("glowColor") or "#a855f7")
        gh = _hex6(gc, "a855f7")
        r_, g_, b_ = (int(gh[i:i + 2], 16) for i in (0, 2, 4))
        glow_first = len(graph)              # the line that holds the start of the chain (sendcmd goes there)
        graph.append(f"[{k}:v]" + ",".join(chain) + f",split=2[ga{k}][gb{k}]")
        # Two chained stages, like two CSS drop-shadow() filters: each blurs the silhouette of what
        # came before it, tints it with the glow colour and puts it underneath.
        for stage, (a_, b_lab, out_lab) in enumerate(((f"ga{k}", f"gb{k}", f"gc{k}"), (f"gd{k}", f"ge{k}", f"gf{k}"))):
            nm = f"{k}{'xy'[stage]}"
            if stage:
                graph.append(f"[gc{k}]split=2[gd{k}][ge{k}]")
            halo = [f"lutrgb=r={r_}:g={g_}:b={b_}", "gblur@g%s=sigma=%.4f" % (nm, max(1e-4, sig_g(times[0]))),
                    "colorchannelmixer@h%s=aa=%.4f" % (nm, min(1.0, val("glow", times[0]) / 1.5))]
            graph.append(f"[{a_}]" + ",".join(halo) + f"[gh{nm}]")
            graph.append(f"[gh{nm}][{b_lab}]overlay=format=auto[{out_lab}]")
            if varies("glow") or scale_anim:
                cmds_for.append(("gblur@g%s sigma" % nm, lambda t: max(1e-4, sig_g(t))))
            if varies("glow"):
                cmds_for.append(("colorchannelmixer@h%s aa" % nm, lambda t: min(1.0, val("glow", t) / 1.5)))
        src_label, post = f"gf{k}", []
    else:
        src_label, post = None, chain
    if cmds_for:
        lines, prev = [], None
        for t in times:
            row = ["%s %.5f" % (n_, fn(t)) for n_, fn in cmds_for]
            if row != prev:
                lines.append("%.6f %s;" % (t, ", ".join(row)))
                prev = row
        (Path(work) / cmd_name).write_text("\n".join(lines) + "\n", encoding="utf-8")
        sc = f"sendcmd=f={cmd_name}"
        if use_glow:
            # the table is read at the very start of the chain
            graph[glow_first] = graph[glow_first].replace(f"trim=start={s:.4f}:end={e:.4f}", f"trim=start={s:.4f}:end={e:.4f},{sc}", 1)
        else:
            post = post[:cmd_at] + [sc] + post[cmd_at:]
    # turn, then size, then place
    tail = []
    if rotating:
        ang = "(%s)*PI/180" % kf_expr(tr["rot"], "t", s) if "rot" in tr else "%.5f" % math.radians(rest["rot"])
        if size:
            tail.append(f"rotate=a='{ang}':ow={cw}:oh={ch}:c=none")
        else:
            tail.append(f"rotate=a='{ang}':ow='hypot(iw,ih)':oh='hypot(iw,ih)':c=none")
    fexpr = "(%s*%.6f)" % (kf_expr(tr["scale"], "t", s), W / 100.0 / wmax) if scale_anim else None
    if scale_anim:
        tail.append(f"scale=w='iw*{fexpr}':h=-1:eval=frame")
    if src_label:
        graph.append(f"[{src_label}]" + (",".join(tail) if tail else "null") + f"[{label}]")
    else:
        graph.append(f"[{k}:v]" + ",".join(post + tail) + f"[{label}]")
    xc = ("(%s)" % kf_expr(tr["x"], "t", s)) if "x" in tr else "%.4f" % rest["x"]
    yc = ("(%s)" % kf_expr(tr["y"], "t", s)) if "y" in tr else "%.4f" % rest["y"]
    ow = f"{cw}*{fexpr}" if (size and scale_anim) else (f"{cw}" if size else "overlay_w")
    oh = f"{ch}*{fexpr}" if (size and scale_anim) else (f"{ch}" if size else "overlay_h")
    if size and not scale_anim and not rotating:
        pass
    graph.append(f"[{cur}][{label}]overlay=x='W*({xc})/100-({ow})/2':y='H*({yc})/100-({oh})/2':"
                 f"enable='between(t,{s:.3f},{e:.3f})':eof_action=pass[ov{k}]")
    return f"ov{k}"


def _add_images(cmd, graph, cur, images, W, rate, shift=None, H=None, work=None):
    """Add each image as an ffmpeg input and overlay it. shift = start of a parallel piece.

    A still image is decoded, resized, rotated and made see-through only ONCE; the finished
    frame is then simply repeated by the `loop` filter. (`-loop 1` instead re-reads and
    re-decodes the whole file and redoes every filter for every single frame of the video,
    even while the image is not on screen.) The filters and their order are exactly the same,
    so the picture is identical. Animated GIFs still play frame by frame."""
    num, den = rate.split("/")
    for k, im in enumerate(images, 1):
        p = str(im["path"])
        gif = p.lower().endswith(".gif")
        if gif:
            cmd += ["-itsoffset", f"{shift:.6f}"] if shift is not None else []
            cmd += ["-ignore_loop", "0"]
        cmd += ["-i", p] if gif else ["-framerate", rate, "-i", p]  # (rate sets the stream's time base)
        if H and work and _image_animated(im):
            cur = _add_image_anim(graph, cur, k, im, W, H, rate, shift, work)
            continue
        s = max(0.0, float(im.get("start", 0)))
        e = max(s + 0.05, float(im.get("end", s + 5)))
        ch = ["format=rgba"] + _image_look(im, W)
        if not gif:
            ch += ["loop=loop=-1:size=1:start=0",
                   "setpts=round(N*%s/%s/TB%s)" % (den, num, f"+{shift:.6f}/TB" if shift is not None else "")]
        fd = max(0.0, float(im.get("fade", 0) or 0)) / 1000.0
        if fd > 0:
            fd = min(fd, (e - s) / 2)
            ch += [f"fade=t=in:st={s:.3f}:d={fd:.3f}:alpha=1", f"fade=t=out:st={e - fd:.3f}:d={fd:.3f}:alpha=1"]
        graph.append(f"[{k}:v]" + ",".join(ch) + f"[im{k}]")
        x, y = float(im.get("x", 50)) / 100.0, float(im.get("y", 50)) / 100.0
        graph.append(f"[{cur}][im{k}]overlay=x=W*{x:.4f}-w/2:y=H*{y:.4f}-h/2:"
                     f"enable='between(t,{s:.3f},{e:.3f})':shortest=1[ov{k}]")
        cur = f"ov{k}"
    return cur


def _music_tracks(music):
    """The songs to use: a list of dicts with path / delta / trimS / trimE / vol."""
    if not music:
        return []
    tr = music.get("tracks")
    if tr:
        return [t for t in tr if t.get("path")]
    return [music] if music.get("path") else []


def _music_timeline_end(music):
    """Latest timeline time reached by an audible, loaded music track."""
    if not music or music.get("mode", "replace") == "off":
        return 0.0
    end = 0.0
    for track in music.get("tracks") or []:
        if not isinstance(track, dict) or _num(track, "vol", 100) <= 0:
            continue
        source = MUSICS.get(track.get("id"))
        if not source or not source.get("path") or not os.path.exists(source["path"]):
            continue
        duration = max(0.0, _num(track, "dur", 0))
        start = max(0.0, _num(track, "trimS", 0))
        finish = duration if track.get("trimE") in (None, "") else min(
            duration, max(0.0, _num(track, "trimE", duration)))
        if finish <= start:
            continue
        end = max(end, _num(track, "delta", 0) + finish)
    return max(0.0, end)


def _music_one(t, src, label, gvol=1.0, tail=()):
    """One filter line: cut the song, move it to its place in the video, set its volume."""
    delta = float(t.get("delta", 0) or 0)
    try:
        vol = max(0.0, min(200.0, float(t.get("vol", 100)))) / 100.0
    except (TypeError, ValueError):
        vol = 1.0
    mch = []
    # Cut the song: only music-time trimS .. trimE is used; it then starts at video time delta + trimS.
    try:
        ts = max(0.0, float(t.get("trimS") or 0))
    except (TypeError, ValueError):
        ts = 0.0
    try:
        te = float(t.get("trimE")) if t.get("trimE") not in (None, "") else None
    except (TypeError, ValueError):
        te = None
    if ts > 0.0005 or (te is not None and te > ts):
        mch += [f"atrim=start={ts:.3f}" + (f":end={te:.3f}" if te is not None and te > ts else ""),
                "asetpts=PTS-STARTPTS"]
        delta += ts
    # Fade in / out of this song (measured on the part of the song that is used).
    try:
        fi = max(0.0, float(t.get("fi") or 0))
        fo = max(0.0, float(t.get("fo") or 0))
    except (TypeError, ValueError):
        fi = fo = 0.0
    try:
        end_s = te if (te is not None and te > ts) else float(t.get("dur") or 0)
    except (TypeError, ValueError):
        end_s = 0.0
    seg = end_s - ts
    if fi > 0.01:
        mch.append(f"afade=t=in:st=0:d={fi:.3f}")
    if fo > 0.01 and seg > fo:
        mch.append(f"afade=t=out:st={seg - fo:.3f}:d={fo:.3f}")
    if delta > 0.0005:
        mch.append(f"adelay={int(round(delta * 1000))}:all=1")
    elif delta < -0.0005:
        mch += [f"atrim=start={-delta:.3f}", "asetpts=PTS-STARTPTS"]
    mch += [f"volume={vol * gvol:.3f}", *tail]
    return f"[{src}:a:0]" + ",".join(mch) + f"[{label}]"


def _music_graph(music, idx, has_audio, tail=()):
    """Filter lines that cut / place every added song and mix them with (or replace) the video's sound.

    The songs are the ffmpeg inputs idx, idx+1, ... in the order of _music_tracks()."""
    tracks = _music_tracks(music)
    g = []
    for k, t in enumerate(tracks):
        g.append(_music_one(t, idx + k, f"mus{k}", 1.0, tail))
    if len(tracks) == 1:
        g.append("[mus0]anull[mus]")
    else:
        g.append("".join(f"[mus{k}]" for k in range(len(tracks)))
                 + f"amix=inputs={len(tracks)}:duration=longest:normalize=0[mus]")
    if has_audio and music.get("mode") == "mix":
        g.append("[0:a:0][mus]amix=inputs=2:duration=first:normalize=0[abase]")
    else:
        g.append("[mus]anull[abase]")
    return g


def _render_audio(ff, work, video_path, cut_keep, has_audio, music, out_path):
    """The whole audio track (song / mix / cuts) in one quick pass. None if there is none."""
    use_music = bool(_music_tracks(music) and music.get("mode", "replace") != "off")
    if not has_audio and not use_music:
        return None
    cmd = [ff, "-y", "-i", str(video_path)]
    graph = []
    src = "0:a:0" if has_audio else None
    if use_music:
        for t in _music_tracks(music):
            cmd += ["-i", str(t["path"])]
        graph += _music_graph(music, 1, has_audio)
        src = "abase"
    if cut_keep:
        k = len(cut_keep)
        if k > 1:
            graph.append(f"[{src}]asplit={k}" + "".join(f"[sa{i}]" for i in range(k)))
            asrc = [f"[sa{i}]" for i in range(k)]
        else:
            asrc = [f"[{src}]"]
        parts = []
        for i, (a, b) in enumerate(cut_keep):
            graph.append(f"{asrc[i]}atrim=start={a:.3f}:end={b:.3f},asetpts=PTS-STARTPTS[ta{i}]")
            parts.append(f"[ta{i}]")
        graph.append("".join(parts) + f"concat=n={k}:v=0:a=1[aout]")
        amap = ["-map", "[aout]"]
    elif use_music:
        amap = ["-map", "[abase]"]
    else:
        amap = ["-map", "0:a:0"]
    if graph:
        cmd += ["-filter_complex", ";".join(graph)]
    cmd += amap + ["-vn"] + _audio_args() + [str(out_path)]
    if EXPORT_STOP.is_set():
        raise RuntimeError("Export cancelled.")
    res = run_ff(cmd, cwd=work)
    if res.returncode != 0:
        if EXPORT_STOP.is_set():
            raise RuntimeError("Export cancelled.")
        raise RuntimeError("audio pass failed: " + (res.stderr or "")[-400:])
    return out_path


def _burn_parallel(ff, work, video_path, ass_text, ass_glow, ass_mask, out_path, filters,
                   images, keep, cut_keep, size, fps, has_audio, music, encoder, quality,
                   grade=None):
    """Render the video in several pieces at once (one ffmpeg per piece), then join them.

    One ffmpeg process runs the picture effects on only a couple of CPU threads, so
    a long export leaves most of the CPU idle. Several pieces side by side use it all.
    How many run together is limited by the CPU AND by the free memory, every piece gets its
    own share of threads (instead of each one grabbing every core), a piece that dies stops
    the rest at once, and an out-of-memory failure retries with fewer pieces at a time (pieces
    that already finished are kept). Returns a label of what was used, or None if the video
    is too short (or memory too tight) to bother.
    """
    from concurrent.futures import ThreadPoolExecutor, wait, FIRST_EXCEPTION
    W, H = size
    fr = float(fps)
    rate = _rate(fps)
    cpus = os.cpu_count() or 4
    gpu = encoder != "cpu" and has_nvenc(ff)
    total_sec = sum(b - a for a, b in keep)

    heavy = any("minterpolate" in f for f in filters)  # optical-flow blur: one thread per piece
    trail = max([int(m) for f in filters for m in re.findall(r"tmix=frames=(\d+)", f)] or [0])

    def plan(use_gpu):
        # NVIDIA cards only allow a limited number of encodes at once (it depends on the driver), so the
        # number of pieces on the GPU is capped by what the card really accepts (measured once).
        if heavy or ass_mask:
            # Glass/neon composites and optical flow hold several full-size frames
            # in memory; more than two encoders can stall a normal desktop.
            workers = min(2, nvenc_sessions(ff), max(1, cpus - 3)) if use_gpu else min(2, max(1, cpus - 3))
        else:
            workers = min(2, nvenc_sessions(ff), max(1, cpus - 2)) if use_gpu else min(3, max(1, cpus // 4))
        # ...but never more pieces than the free memory can hold (this is what made big exports
        # crawl: dozens of full-size frame buffers per piece, times a piece per core).
        avail = _ram_available()
        if avail:
            workers = min(workers, max(1, int(avail * 0.45 // _worker_bytes(W, H, trail, bool(ass_mask), heavy))))
        n = min(workers * 2, int(total_sec // 3))
        return workers, n

    workers, n = plan(gpu)
    if n < 2 or workers < 2:
        return None
    hwdec = {"args": hw_decode_args(ff, video_path, encoder) if gpu else []}   # GPU decoding of the source
    chunks = _frame_chunks(keep, fps, n)
    if len(chunks) < 2:
        return None

    work = Path(work)
    if ass_text:
        (work / "subs.ass").write_text(ass_text, encoding="utf-8")
    if ass_mask:
        (work / "mask.ass").write_text(ass_mask, encoding="utf-8")
    if ass_glow:
        (work / "glow.ass").write_text(ass_glow, encoding="utf-8")
    # Warm-up frames each piece renders before its start so blur / motion blur is settled.
    # Only the motion-blur trail (plus a few frames for the motion estimator) looks back in
    # time, so a fixed 0.5 s was mostly wasted work in the slowest filter of every piece.
    pre = 0
    if filters:
        pre = 3
        tm = max([int(m) for f in filters for m in re.findall(r"tmix=frames=(\d+)", f)] or [0])
        mi = re.search(r"minterpolate=fps=([0-9./]+)", ",".join(filters))
        try:
            subs = max(1, int(round(float(Fraction(mi.group(1))) / fr))) if mi else 1
        except Exception:
            subs = 1
        if tm:
            pre = max(pre, int(math.ceil(tm / float(subs))) + 4)
        if mi:
            pre = max(pre, 6, int(math.ceil(0.25 * fr)))
    done_s = {i: 0.0 for i in range(len(chunks))}  # seconds finished per piece (for the progress bar)
    finished = set()                               # pieces that are completely rendered
    halt = threading.Event()                       # a piece failed: don't start any more pieces
    stop = threading.Event()                       # ...and (when giving up) kill the running ones

    def on_chunk(i, sec):
        done_s[i] = sec
        prog_set(0.02 + 0.90 * min(1.0, sum(done_s.values()) / max(total_sec, 1.0)))

    def render(idx, a, b, use_gpu, th):
        if idx in finished or halt.is_set():
            return
        s0f = max(0, a - pre)
        s0 = s0f / fr
        a_t, b_t, q = a / fr, b / fr, 0.25 / fr
        span = b_t - s0 + 0.3
        cmd = [ff, "-y"] + _thread_args(ff, th) + ["-threads", str(th)]
        cmd += (hwdec["args"] if use_gpu else []) + ["-ss", f"{s0:.6f}", "-t", f"{span:.6f}", "-i", str(video_path)]
        # Put this piece back on the real timeline so lyrics, images and effects line up.
        graph = [f"[0:v]setpts=PTS+{s0:.6f}/TB[c0]"]
        cur = "c0"
        if filters:
            graph.append(f"[{cur}]" + ",".join(filters) + "[fx]")
            cur = "fx"
        cur = _add_images(cmd, graph, cur, images, W, rate, s0, H, str(work))
        if ass_mask:
            lg, cur = _letter_graph(cur, W, H, rate, span, f",setpts=PTS+{s0:.6f}/TB",
                                    bool(ass_glow), grade)
            graph += lg
        if ass_text:
            graph.append(f"[{cur}]format=yuv444p,{_ass_filter('subs.ass')}[sub]")
            cur = "sub"
        # Keep exactly this piece's frames (drops the warm-up), then start its clock at 0.
        graph.append(f"[{cur}]trim=start={a_t - q:.6f}:end={b_t - q:.6f},setpts=PTS-STARTPTS[vout]")
        vc, _label, _g = video_codec(ff, "auto" if use_gpu else "cpu", quality, th, size=size)
        cmd += ["-filter_complex", ";".join(graph), "-map", "[vout]", "-an"] + vc
        cmd += ["-r", rate, "-f", "mpegts", f"chunk_{idx:03d}.ts"]
        res = run_ff(cmd, str(work), lambda s: on_chunk(idx, s), stop)
        if res.returncode != 0 and use_gpu and hwdec["args"] and not stop.is_set() and not EXPORT_STOP.is_set():
            hwdec["args"] = []      # GPU decoding failed on this file: all pieces decode on the CPU from now on
            res = run_ff(_strip_hwaccel(cmd), str(work), lambda s: on_chunk(idx, s), stop)
        if res.returncode != 0:
            if stop.is_set():
                return  # killed because another piece failed; that error is the one to report
            raise RuntimeError("piece %d failed: %s" % (idx, (res.stderr or "")[-400:]))
        finished.add(idx)

    def run_all(use_gpu, nworkers, kill_on_fail):
        th = max(2, cpus // nworkers)
        halt.clear()
        stop.clear()
        with ThreadPoolExecutor(max_workers=nworkers) as ex:
            futs = [ex.submit(render, i, a, b, use_gpu, th) for i, (a, b) in enumerate(chunks)]
            try:
                done, _pending = wait(futs, return_when=FIRST_EXCEPTION)
                for f in done:
                    f.result()
            except BaseException:
                halt.set()            # skip the pieces still waiting
                if kill_on_fail:
                    stop.set()        # and stop the running ones (they would be redone anyway)
                raise

    used = "NVIDIA GPU (NVENC)" if gpu else "CPU (x264)"
    prog_set(0.02, "Rendering video")
    retries = 0
    while True:
        try:
            run_all(gpu, workers, gpu or workers <= 1 or retries >= 2)
            break
        except Exception:
            if EXPORT_STOP.is_set():
                raise RuntimeError("Export cancelled.")
            if gpu:
                # GPU encode refused (too many sessions / old driver): redo every piece on the CPU.
                gpu = False
                used = "CPU (x264)"
                finished.clear()
                for k in done_s:
                    done_s[k] = 0.0
                workers, _n = plan(False)
            elif workers > 1 and retries < 2:
                # Most likely out of memory: fewer pieces at a time (finished pieces are kept).
                retries += 1
                workers = max(1, workers // 2)
                for k in done_s:
                    if k not in finished:
                        done_s[k] = 0.0
            else:
                raise

    prog_set(0.93, "Mixing audio")
    audio = _render_audio(ff, work, video_path, cut_keep, has_audio, music, work / "audio.m4a")
    prog_set(0.97, "Joining pieces")
    (work / "concat.txt").write_text(
        "".join(f"file 'chunk_{i:03d}.ts'\n" for i in range(len(chunks))), encoding="utf-8")
    cmd = [ff, "-y", "-f", "concat", "-safe", "0", "-i", "concat.txt"]
    if audio:
        cmd += ["-i", str(audio)]
    cmd += ["-map", "0:v:0"] + (["-map", "1:a:0"] if audio else [])
    cmd += ["-c", "copy", "-movflags", "+faststart", str(out_path)]
    if EXPORT_STOP.is_set():
        raise RuntimeError("Export cancelled.")
    res = run_ff(cmd, cwd=str(work))
    if res.returncode != 0:
        if EXPORT_STOP.is_set():
            raise RuntimeError("Export cancelled.")
        raise RuntimeError("joining the pieces failed: " + (res.stderr or "")[-400:])
    return f"{used}{' + GPU decode' if gpu and hwdec['args'] else ''}, {len(chunks)} pieces, {workers} at a time"


def burn_video(video_path, ass_text, out_path, filters, images, cuts, duration, size,
               fps, has_audio, music=None, ass_glow=None, ass_mask=None,
               encoder="auto", quality="high", grade=None, cinema=None):
    """Render the video with effects, added images, lyrics and cuts."""
    ff = find_ffmpeg()
    if not ff:
        raise RuntimeError(
            "ffmpeg was not found. Install it with:  winget install Gyan.FFmpeg  "
            "(then close and reopen PowerShell and restart this app)."
        )
    W, H = size
    keep = _keep_segments(cuts, duration) if cuts else None
    work = tempfile.mkdtemp()
    try:
        # Moving bars must use one unbroken timeline, so opening and closing
        # positions never reset at the boundaries of parallel render chunks.
        moving_bars = bool(cinema and _num(cinema, "lbox", 0) > 0 and
                           (cinema.get("lboxAnim") in ("in", "out", "inout") or
                            _num(cinema,"lboxEnd",0) > _num(cinema,"lboxStart",0)+.3))
        if (filters or images or ass_text) and duration > 6 and not moving_bars and not any(
                f.startswith("tmix=") or "minterpolate=" in f for f in filters):
            # Temporal blur/interpolation keeps internal history. Splitting at
            # clip chunks can produce ghosted seams or uneven frame pacing.
            # Render one continuous stream whenever those filters are enabled.
            try:
                done = _burn_parallel(ff, work, video_path, ass_text, ass_glow, ass_mask, out_path,
                                      filters, images, keep or [(0.0, duration)], keep, size, fps,
                                      has_audio, music, encoder, quality, grade)
                if done:
                    return done
            except Exception as e:
                if EXPORT_STOP.is_set():
                    raise RuntimeError("Export cancelled.")
                print("Parallel render failed, using a single pass instead:", str(e)[-300:])
        # Run inside the temp folder with a plain filename so Windows paths
        # (C:\...) never have to be escaped inside the ffmpeg filter.
        if ass_text:
            (Path(work) / "subs.ass").write_text(ass_text, encoding="utf-8")
        hw = hw_decode_args(ff, video_path, encoder) if (filters or images or ass_text or ass_mask or keep) else []
        cmd = [ff, "-y"] + hw + ["-i", str(video_path)]
        graph = []
        cur = "0:v"
        if filters:
            graph.append(f"[{cur}]" + ",".join(filters) + "[fx]")
            cur = "fx"
        cur = _cinematic_bar_graph(graph, cur, W, H, fps, duration, cinema)
        # Images go on top of the video (and under the lyrics).
        cur = _add_images(cmd, graph, cur, images, W, _rate(fps), None, H, work)
        if ass_mask:
            # Glow / grade are built on a copy of the picture, then the letter shapes are
            # swapped back in, so the glow never tints the letters (see _letter_graph).
            (Path(work) / "mask.ass").write_text(ass_mask, encoding="utf-8")
            if ass_glow:
                (Path(work) / "glow.ass").write_text(ass_glow, encoding="utf-8")
            kd = duration if duration > 0 else 36000.0
            lg, cur = _letter_graph(cur, W, H, _rate(fps), kd, "", bool(ass_glow), grade)
            graph += lg
        if ass_text:
            graph.append(f"[{cur}]format=yuv444p,{_ass_filter('subs.ass')}[sub]")
            cur = "sub"
        # Cuts are applied last, so lyrics and images stay in sync with the video.
        # Audio: the video's own sound, and/or the song added in the editor.
        asrc_label = "0:a:0" if has_audio else None
        amap = ["-map", "0:a:0?"]
        extra_out = []
        if music and _music_tracks(music) and music.get("mode", "replace") != "off":
            mi = 1 + len(images)  # input index of the first song (after the images)
            for t in _music_tracks(music):
                cmd += ["-i", str(t["path"])]
            graph += _music_graph(music, mi, has_audio,
                                  ["apad", f"atrim=end={duration:.3f}"] if duration > 0 else [])
            extra_out = [] if duration > 0 else ["-shortest"]
            asrc_label = "abase"
            amap = ["-map", "[abase]"]
        if keep:
            k = len(keep)
            if k > 1:
                graph.append(f"[{cur}]split={k}" + "".join(f"[sv{i}]" for i in range(k)))
                vs = [f"[sv{i}]" for i in range(k)]
            else:
                vs = [f"[{cur}]"]
            asrc = []
            if asrc_label:
                if k > 1:
                    graph.append(f"[{asrc_label}]asplit={k}" + "".join(f"[sa{i}]" for i in range(k)))
                    asrc = [f"[sa{i}]" for i in range(k)]
                else:
                    asrc = [f"[{asrc_label}]"]
            parts = []
            for i, (a, b) in enumerate(keep):
                graph.append(f"{vs[i]}trim=start={a:.3f}:end={b:.3f},setpts=PTS-STARTPTS[tv{i}]")
                if asrc_label:
                    graph.append(f"{asrc[i]}atrim=start={a:.3f}:end={b:.3f},asetpts=PTS-STARTPTS[ta{i}]")
                    parts.append(f"[tv{i}][ta{i}]")
                else:
                    parts.append(f"[tv{i}]")
            graph.append("".join(parts) + f"concat=n={k}:v=1:a={1 if asrc_label else 0}[vout]"
                         + ("[aout]" if asrc_label else ""))
            cur = "vout"
            amap = ["-map", "[aout]"] if asrc_label else []
        vcodec, used, gpu = None, "no re-encode", False
        if not graph and Path(video_path).suffix.lower() in (".mp4", ".mov", ".m4v"):
            # Nothing to draw: just copy the streams (instant, no quality loss).
            cmd = [ff, "-y", "-i", str(video_path), "-c", "copy"]
            tail = []
        else:
            if graph:
                cmd += ["-filter_complex", ";".join(graph)]
            cmd += ["-map", "0:v:0" if cur == "0:v" else f"[{cur}]"] + amap
            if cur == "0:v" and Path(video_path).suffix.lower() in (".mp4", ".mov", ".m4v"):
                vcodec = ["-c:v", "copy"]  # picture untouched (only the sound changes)
            else:
                vcodec, used, gpu = video_codec(ff, encoder, quality, size=size)
            tail = _audio_args() + extra_out
        # Cap the output at the resolved timeline end (video end or a longer audible music tail).
        tail += (["-t", f"{duration:.3f}"] if duration > 0 else [])
        tail += ["-movflags", "+faststart", str(out_path)]

        tot = sum(b - a for a, b in keep) if keep else float(duration or 0)

        def run(vc):
            prog_set(0.02, "Rendering video")
            return run_ff(cmd + (vc or []) + tail, work,
                          (lambda s: prog_set(0.02 + 0.96 * min(1.0, s / tot))) if tot > 0 else None)

        res = run(vcodec)
        if EXPORT_STOP.is_set():
            raise RuntimeError("Export cancelled.")
        if res.returncode != 0 and hw and gpu and "-hwaccel" in cmd:
            cmd[:] = _strip_hwaccel(cmd)        # GPU decoding failed on this file: decode on the CPU, still encode on the GPU
            used = used + " (CPU decode)"
            res = run(vcodec)
        if res.returncode != 0 and gpu:
            # The GPU encoder failed (old driver, GPU busy...): redo it on the CPU.
            vcodec, used, gpu = video_codec(ff, "cpu", quality, size=size)
            res = run(vcodec)
        if res.returncode != 0:
            err = res.stderr or ""
            if "No such filter" in err:
                raise RuntimeError(
                    "This ffmpeg build is missing a filter (needs subtitles and minterpolate support). Install the "
                    "full build with:  winget install Gyan.FFmpeg  (then reopen PowerShell and restart the app)."
                )
            raise RuntimeError("ffmpeg failed: " + err[-500:])
        return used
    finally:
        if EXPORT_STOP.is_set():
            try:
                Path(out_path).unlink(missing_ok=True)
            except OSError:
                pass
        shutil.rmtree(work, ignore_errors=True)


# ----------------------------------------------------------------------------
# Smooth preview: a light copy ("proxy") of every video, used only by the editor's preview
# ----------------------------------------------------------------------------
# Originals can be expensive to decode and seek in the browser. The proxy retains
# up to 1440p with a high-quality H.264 encode and short keyframe spacing. This
# improves preview fidelity without changing export (which reads the original).
PROXIES = {}   # video id -> {"state": "working" | "ready" | "error" | "cancelled", "path": file, "src": source file}
PROXY_HEIGHT = 1440


def _proxy_cmd(ff, src, out, fps, gpu, hw, profile="hq"):
    # High-frame-rate footage costs twice as much to decode. Use a high-quality
    # 1080p proxy for 50/60+ fps and preserve 1440p for ordinary frame rates.
    # Both are editing proxies only: exports always use the original source.
    fr = float(fps)
    lite = profile == "lite"
    preview_height = 720 if lite else (1080 if fr > 45 else PROXY_HEIGHT)
    resize_filter = "fast_bilinear" if lite else ("bicubic" if fr > 45 else "lanczos")
    # Preserve source timestamps/frame rate: no fps=60, -r 60 or frame dropping.
    # 140fps input uses roughly 1-second GOPs, not 4-5 keyframes every second.
    g = int(max(12, min(180, round(fr))))
    th = str(max(1, min(8, (os.cpu_count() or 4) // 4)))
    vf = f"scale=-2:'min({preview_height},ih)':flags={resize_filter},format=yuv420p"
    cmd = [ff, "-y", "-hide_banner", "-loglevel", "error", "-nostdin"] + list(hw) + [
        "-threads", th, "-i", str(src), "-map", "0:v:0", "-map", "0:a:0?", "-vf", vf, "-threads", th]
    if gpu:
        cmd += ["-c:v", "h264_nvenc", "-preset", "p2" if lite else "p4", "-rc", "vbr",
                "-cq", "22" if lite else "17", "-b:v", "0", "-maxrate", "18M" if lite else "35M",
                "-bufsize", "36M" if lite else "70M", "-bf", "0", "-g", str(g), "-profile:v", "high"]
    else:
        cmd += ["-c:v", "libx264", "-preset", "veryfast" if lite else "fast", "-crf", "22" if lite else "16",
                "-maxrate", "18M" if lite else "35M", "-bufsize", "36M" if lite else "70M",
                "-bf", "0", "-g", str(g), "-profile:v", "high"]
    return cmd + ["-c:a", "aac", "-b:a", "160k", "-ac", "2", "-movflags", "+faststart", str(out)]


def _proc_suspend(pid, on):
    """Freeze / unfreeze a background process (it keeps its progress; it just stops using CPU and GPU)."""
    try:
        if os.name == "nt":
            import ctypes
            h = ctypes.windll.kernel32.OpenProcess(0x0800, False, int(pid))      # PROCESS_SUSPEND_RESUME
            if h:
                try:
                    (ctypes.windll.ntdll.NtSuspendProcess if on else ctypes.windll.ntdll.NtResumeProcess)(h)
                finally:
                    ctypes.windll.kernel32.CloseHandle(h)
                return True
        else:
            import signal
            os.kill(pid, signal.SIGSTOP if on else signal.SIGCONT)
            return True
    except Exception:
        pass
    return False


def _preview_playing():
    return time.time() - PLAY["t"] < 3.0


def _run_proxy(cmd, info):
    """Run one proxy encode in the background (low priority). It stops at once when the video is dropped and it
    is frozen while the preview is playing, so it can never make playback stutter or crawl."""
    p = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, **_PROC_KW)
    _deprioritize(p.pid)
    info["proc"] = p
    box = []
    t = threading.Thread(target=lambda: box.append(p.stderr.read()), daemon=True)
    t.start()
    frozen = False
    while p.poll() is None:
        gu = info.get("grace_until")
        if gu and time.time() > gu:             # closed and not reopened in time: stop wasting CPU on it
            info["cancel"] = True
        if info.get("cancel"):
            try:
                p.kill()
            except OSError:
                pass
            break
        want = _preview_playing()
        if want != frozen and _proc_suspend(p.pid, want):
            frozen = want
        time.sleep(0.25)
    if frozen:
        _proc_suspend(p.pid, False)
    p.wait()
    t.join(timeout=3)
    return p.returncode, (box[0] if box else b"")


def _proxy_worker(vid, src, info):
    with _idle_lock:
        IDLE["busy"] += 1              # making the preview copy is work, not idle time
    out, ok = None, False
    try:
        ff = find_ffmpeg()
        if ff:
            cached = info.get("cache")
            fd, out = tempfile.mkstemp(suffix="_proxy.mp4", dir=str(_cache_dir("proxy")) if cached else None)
            os.close(fd)
            fps = media_info(src)[0]
            gpu = has_nvenc(ff)
            tries = []
            if gpu:
                hwa = hw_decode_args(ff, src)
                if hwa:
                    tries.append((True, hwa))
                tries.append((True, []))
            tries.append((False, []))
            for use_gpu, hwa in tries:
                if info.get("cancel"):
                    break
                rc, err = _run_proxy(_proxy_cmd(ff, src, out, fps, use_gpu, hwa, info.get("profile", "hq")), info)
                if rc == 0 and os.path.getsize(out) > 0:
                    ok = True
                    break
                if not info.get("cancel"):
                    print("Preview copy attempt failed (%s): %s" % ("GPU" if use_gpu else "CPU",
                          (err or b"").decode("utf-8", "replace").strip()[-200:]))
    except Exception as e:
        print("Could not make the preview copy:", str(e)[:200])
    finally:
        cached, published = info.get("cache"), False
        if cached and PROXY_ORPHANS.get(str(cached)) is info:
            PROXY_ORPHANS.pop(str(cached), None)
        vid, src = info.get("vid") or vid, info.get("src") or src      # it may have been taken over by a reopened video
        if ok and cached and out:
            try:
                os.replace(out, cached)      # finished work is kept for next time, even if the video was just dropped
                out, published = str(cached), True
            except OSError:
                pass
        cur = VIDEOS.get(vid)
        if ok and not info.get("cancel") and cur and cur.get("path") == src and PROXIES.get(vid) is info:
            info.update(state="ready", path=out, keep=published)
        else:
            if out and not published:
                try:
                    os.unlink(out)
                except OSError:
                    pass
            info["state"] = "cancelled" if info.get("cancel") else "error"
        info.pop("proc", None)
        with _idle_lock:
            IDLE["busy"] -= 1
            IDLE["last"] = time.time()


PROXY_ORPHANS = {}     # cache path -> an encode whose video was just closed; kept a little while in case it is reopened


def drop_proxy(vid, grace=0):
    """Forget (and delete) the preview copy of one video. With `grace`, an encode that is still running is kept for that
    many seconds, so closing and reopening the same project does not throw away the work done so far."""
    info = PROXIES.pop(vid, None)
    if not info:
        return
    if grace and info.get("state") == "working" and info.get("cache"):
        info["grace_until"] = time.time() + grace
        info["vid"] = None
        PROXY_ORPHANS[str(info["cache"])] = info
        return
    info["cancel"] = True
    p = info.get("proc")
    if p is not None and p.poll() is None:
        try:
            p.kill()
        except OSError:
            pass
    path = info.get("path")
    if path and not info.get("keep"):        # a copy in the cache folder stays for the next time
        try:
            os.unlink(path)
        except OSError:
            pass


def start_proxy(vid, src, fp=None, profile="hq"):
    profile = "lite" if profile == "lite" else "hq"
    old = PROXIES.get(vid)
    if old and old.get("src") == src and old.get("profile", "hq") == profile and old.get("state") in ("working", "ready"):
        return
    drop_proxy(vid)
    info = {"state": "working", "path": None, "src": src, "profile": profile}
    PROXIES[vid] = info
    if fp:
        cached = _cache_dir("proxy") / ("proxy_%s_v%s_%s.mp4" % (fp, _PROXY_VER, profile))
        try:
            if cached.exists() and cached.stat().st_size > 0:      # made before: ready at once, nothing to encode
                _touch(cached)
                info.update(state="ready", path=str(cached), keep=True)
                return
        except OSError:
            pass
        job = PROXY_ORPHANS.pop(str(cached), None)
        if job and job.get("state") == "working" and not job.get("cancel"):     # the same video is still being encoded: carry on with it
            job.update(grace_until=None, vid=vid, src=src)
            PROXIES[vid] = job
            return
        info["cache"] = cached
    threading.Thread(target=_proxy_worker, args=(vid, src, info), daemon=True).start()


# ----------------------------------------------------------------------------
# Library: browse the clips Medal (medal.tv) saved on this PC
# ----------------------------------------------------------------------------
LIB_EXTS = {".mp4", ".mov", ".mkv", ".webm", ".m4v", ".avi"}
LIB_SETTINGS = OUT_DIR / "library.json"
LIB = {"folder": "", "files": {}, "meta": {}}
LIB_THUMBS = OUT_DIR / "libthumbs"


def lib_candidates():
    """Places Medal usually keeps its clips (it lets people change this, so the folder can be set by hand)."""
    home = Path.home()
    names = [("Videos", "Medal", "Clips"), ("Videos", "Medal"), ("Movies", "Medal"), ("Medal", "Clips"), ("Medal",),
             ("Videos", "Medal.tv"), ("Documents", "Medal")]
    out = [home.joinpath(*n) for n in names]
    for env in ("OneDrive", "OneDriveConsumer"):
        base = os.environ.get(env)
        if base:
            out += [Path(base, "Videos", "Medal", "Clips"), Path(base, "Videos", "Medal")]
    for drive in "DEFG":
        out += [Path(drive + ":/Medal/Clips"), Path(drive + ":/Medal"), Path(drive + ":/Videos/Medal")]
    seen, res = set(), []
    for c in out:
        if str(c) not in seen:
            seen.add(str(c))
            res.append(c)
    return res


def lib_has_videos(folder, depth=6):
    """True when the folder holds at least one video file (stops at the first one found)."""
    try:
        base = len(Path(folder).parts)
        for dp, dn, fn in os.walk(folder):
            if len(Path(dp).parts) - base >= depth:
                dn[:] = []
            if any(Path(n).suffix.lower() in LIB_EXTS for n in fn):
                return True
    except OSError:
        pass
    return False


def lib_load():
    """Use the saved folder if it still has videos, otherwise the first usual Medal folder that does."""
    saved = ""
    try:
        saved = json.loads(LIB_SETTINGS.read_text(encoding="utf-8")).get("folder", "")
    except Exception:
        pass
    folder = ""
    if saved and Path(saved).is_dir() and lib_has_videos(saved):
        folder = saved
    if not folder:
        existing = []
        for c in lib_candidates():
            try:
                if c.is_dir():
                    existing.append(c)
                    if lib_has_videos(c):
                        folder = str(c)
                        break
            except OSError:
                pass
        if not folder:
            folder = saved if saved and Path(saved).is_dir() else (str(existing[0]) if existing else "")
    LIB["folder"] = folder


def lib_set_folder(folder):
    p = Path(os.path.expanduser(str(folder).strip().strip('"'))).resolve()
    if not p.is_dir():
        raise ValueError("That folder does not exist.")
    LIB["folder"] = str(p)
    LIB["files"] = {}
    try:
        LIB_SETTINGS.write_text(json.dumps({"folder": str(p)}), encoding="utf-8")
    except OSError:
        pass


LIB_META_FILE = OUT_DIR / "libmeta.json"
LIB["dur"] = {}
LIB["pending"] = 0
LIB["worker"] = False
try:
    LIB["dur"] = json.loads(LIB_META_FILE.read_text(encoding="utf-8"))
except Exception:
    pass


def lib_game(rel, stem):
    """Which game a clip is from: Medal keeps clips in a folder per game; otherwise guess from the file name."""
    parts = Path(rel).parts
    if len(parts) > 1:
        g = parts[0].strip()
        if g.lower() not in ("clips", "medal", "videos"):
            return g
        if len(parts) > 2:
            return parts[1].strip()
    m = re.match(r"^(?:medal ?tv)?[ _-]*([A-Za-z][A-Za-z0-9 .'&+-]*?)[ _-]*(?:19|20)\d{2}", stem, re.I)
    if m and len(m.group(1)) > 1:
        return re.sub(r"(?<=[a-z])(?=[A-Z])", " ", m.group(1)).strip()
    return "Other"


def _lib_dur_worker(todo):
    n = 0
    try:
        for key, path in todo:
            while _preview_playing():
                time.sleep(1.0)
            _, _, dur = media_size_duration(str(path))
            LIB["dur"][key] = round(dur, 2)
            LIB["pending"] = max(0, LIB["pending"] - 1)
            n += 1
            if n % 25 == 0:
                _lib_save_dur()
    finally:
        LIB["pending"] = 0
        LIB["worker"] = False
        _lib_save_dur()


def _lib_save_dur():
    try:
        LIB_META_FILE.write_text(json.dumps(LIB["dur"]), encoding="utf-8")
    except OSError:
        pass


def lib_scan():
    """List the video files under the Medal folder (newest first). Ids map to paths that stay inside the folder."""
    import hashlib
    root = Path(LIB["folder"]) if LIB["folder"] else None
    files, items, todo = {}, [], []
    if root and root.is_dir():
        root = root.resolve()
        base_depth = len(root.parts)
        for dp, dn, fn in os.walk(root):
            if len(Path(dp).parts) - base_depth >= 6:
                dn[:] = []
            for name in fn:
                if Path(name).suffix.lower() not in LIB_EXTS:
                    continue
                fp = Path(dp, name)
                try:
                    st = fp.stat()
                except OSError:
                    continue
                rel = str(fp.relative_to(root))
                cid = hashlib.sha1(rel.encode("utf-8", "replace")).hexdigest()[:12]
                key = "%s|%d|%d" % (rel, st.st_size, int(st.st_mtime))
                files[cid] = fp
                dur = LIB["dur"].get(key)
                if dur is None:
                    todo.append((key, fp, st.st_mtime))
                items.append({"id": cid, "name": fp.stem, "ext": fp.suffix.lower().lstrip("."), "size": st.st_size,
                              "mtime": int(st.st_mtime), "dur": dur, "game": lib_game(rel, fp.stem),
                              "sub": str(Path(rel).parent) if Path(rel).parent != Path(".") else ""})
                if len(items) >= 5000:
                    break
            if len(items) >= 5000:
                break
    LIB["files"] = files
    if todo and not LIB["worker"]:
        todo.sort(key=lambda t: t[2], reverse=True)
        LIB["worker"] = True
        LIB["pending"] = len(todo)
        threading.Thread(target=_lib_dur_worker, args=([(k, f) for k, f, _ in todo],), daemon=True).start()
    items.sort(key=lambda i: i["mtime"], reverse=True)
    return items


def lib_delete(cid):
    """Delete one clip: to the recycle bin when send2trash is installed, otherwise for good."""
    fp = LIB["files"].get(cid)
    root = Path(LIB["folder"]).resolve() if LIB["folder"] else None
    if not fp or not root:
        raise ValueError("That clip is not in the library any more.")
    fp = fp.resolve()
    fp.relative_to(root)           # raises if it is outside the Medal folder
    if not fp.is_file():
        raise ValueError("That file is already gone.")
    how = "deleted"
    try:
        from send2trash import send2trash
        send2trash(str(fp))
        how = "recycle bin"
    except ImportError:
        os.remove(fp)
    LIB["files"].pop(cid, None)
    return how


FILM_FRAMES = 12
_filmstrip_lock = threading.Lock()


def video_filmstrip(path, fingerprint=None):
    """Cache a small atlas from evenly spaced seeks, with one decoder active at a time."""
    import av
    import numpy as np

    key = fingerprint or _fingerprint(path)
    out = _cache_dir("filmstrip") / f"{key}-v2.jpg"
    with _filmstrip_lock:
        if out.is_file():
            _touch(out)
            return out
        width, height = 128, 72
        atlas = np.zeros((height, width * FILM_FRAMES, 3), dtype=np.uint8)
        with av.open(str(path)) as media:
            stream = media.streams.video[0]
            stream.codec_context.thread_count = 1
            stream.codec_context.skip_frame = "NONKEY"
            duration = (float(stream.duration * stream.time_base) if stream.duration else
                        (media.duration or 0) / av.time_base)
            previous = None
            for i in range(FILM_FRAMES):
                target = (stream.start_time or 0) + int(duration * (i + 0.5) / FILM_FRAMES / stream.time_base)
                media.seek(target, stream=stream)
                frame = next(media.decode(stream), None)
                if frame is not None:
                    scale = min(width / frame.width, height / frame.height)
                    w, h = max(1, round(frame.width * scale)), max(1, round(frame.height * scale))
                    previous = frame.reformat(width=w, height=h, format="rgb24").to_ndarray()
                if previous is not None:
                    h, w = previous.shape[:2]
                    x, y = i * width + (width - w) // 2, (height - h) // 2
                    atlas[y:y+h, x:x+w] = previous
        if previous is None:
            raise ValueError("No video frames")
        encoder = av.CodecContext.create("mjpeg", "w")
        encoder.width, encoder.height = width * FILM_FRAMES, height
        encoder.pix_fmt = "yuvj420p"
        encoder.time_base = Fraction(1, 25)
        frame = av.VideoFrame.from_ndarray(atlas, format="rgb24").reformat(format="yuvj420p")
        data = b"".join(map(bytes, encoder.encode(frame) + encoder.encode(None)))
        _atomic_write(out, data)
        return out


def lib_thumb(cid):
    """A small JPEG from the first second of a clip (made once, then reused)."""
    import hashlib
    fp = LIB["files"].get(cid)
    if not fp or not fp.is_file():
        return None
    st = fp.stat()
    key = hashlib.sha1(("%s|%d|%d" % (fp, st.st_size, st.st_mtime)).encode("utf-8", "replace")).hexdigest()[:20]
    out = LIB_THUMBS / (key + ".jpg")
    if out.is_file():
        return out
    ff = find_ffmpeg()
    if not ff:
        return None
    LIB_THUMBS.mkdir(exist_ok=True)
    for ss in ("1", "0"):
        try:
            subprocess.run([ff, "-hide_banner", "-loglevel", "error", "-y", "-ss", ss, "-i", str(fp), "-frames:v", "1",
                            "-vf", "scale=320:-2", "-q:v", "5", str(out)], capture_output=True, timeout=30, **_PROC_KW)
        except Exception:
            pass
        if out.is_file() and out.stat().st_size > 0:
            return out
    return None


_hover_encode = threading.Semaphore(2)
_hover_locks = [threading.Lock() for _ in range(32)]


def lib_hover_video(source):
    """Make a short, silent H.264 preview for browsers without the source codec."""
    stat = source.stat()
    key = hashlib.sha256(os.fsencode(source) + f"|{stat.st_size}|{stat.st_mtime_ns}".encode()).hexdigest()
    out = _cache_dir("medal-preview") / (key + ".mp4")
    with _hover_locks[int(key[:2], 16) % len(_hover_locks)]:
        if out.is_file() and out.stat().st_size:
            _touch(out)
            return out
        with _hover_encode, tempfile.TemporaryDirectory(dir=out.parent) as temp:
            clip = Path(temp) / "preview.mp4"
            ff = find_ffmpeg()
            if not ff:
                raise RuntimeError("FFmpeg is required for Medal preview.")
            cmd = [ff, "-v", "error", "-nostdin", "-threads", "2", "-i", str(source),
                   "-t", "6", "-map", "0:v:0", "-an", "-sn", "-dn", "-vf",
                   "fps=15,scale=480:270:force_original_aspect_ratio=decrease:force_divisible_by=2,setsar=1",
                   "-c:v", "libx264", "-threads", "2", "-preset", "veryfast", "-pix_fmt", "yuv420p",
                   "-movflags", "+faststart", str(clip)]
            subprocess.run(cmd, check=True, capture_output=True, timeout=60, **_PROC_KW)
            os.replace(clip, out)
        return out


def lib_meta(cid):
    if cid in LIB["meta"]:
        return LIB["meta"][cid]
    fp = LIB["files"].get(cid)
    if not fp or not fp.is_file():
        return None
    w, h, dur = media_size_duration(str(fp))
    LIB["meta"][cid] = {"w": w, "h": h, "dur": round(dur, 2)}
    return LIB["meta"][cid]


lib_load()



# ----------------------------------------------------------------------------
# Web server
# ----------------------------------------------------------------------------

# ----------------------------------------------------------------------------
# Projects (.lyricsproj), auto-save and crash recovery
# ----------------------------------------------------------------------------
PROJ_DIR = OUT_DIR / "projects"
AUTO_DIR = OUT_DIR / "autosave"
PROJ_EXT = ".lyricsproj"


def _proj_name(n):
    n = re.sub(r'[<>:"/\\|?*\x00-\x1f]', "_", str(n or "")).strip(" .")[:80]
    if n.upper() in {"CON", "PRN", "AUX", "NUL"} or re.match(r"^(COM|LPT)[1-9]$", n, re.I):
        n = "_" + n
    return n or "Untitled"


def _proj_path(name):
    return PROJ_DIR / (_proj_name(name) + PROJ_EXT)


def _gather_media(project):
    """Find the file of every video / song / image the project uses and give each record its 'member'
    (its name inside the project). Returns ([(member, source path)], [names that could not be found])."""
    items, missing = [], []

    def take(kind, rec, key, table):
        ident = str(rec.get(key) or "")
        src = table.get(ident)
        src = src.get("path") if isinstance(src, dict) else src
        if ident and src and os.path.exists(src):
            ext = re.sub(r"[^0-9a-z.]", "", Path(str(src)).suffix.lower())[:8] or ".bin"
            rec["member"] = "media/%s_%s%s" % (kind, re.sub(r"[^0-9a-zA-Z_-]", "", ident), ext)
            items.append((rec["member"], src))
        else:
            rec.pop("member", None)
            missing.append(str(rec.get("name") or ident or kind))

    for r in project.get("videos") or []:
        take("video", r, "id", VIDEOS)
    for r in project.get("music") or []:
        take("music", r, "id", MUSICS)
    for r in project.get("images") or []:
        take("image", r, "sid", IMAGES)
    return items, missing


def _clean_project(project):
    if not isinstance(project, dict):
        raise ValueError("No project data.")
    for k in ("videos", "music", "images"):
        project[k] = [r for r in (project.get(k) or []) if isinstance(r, dict)]
    return project


def _save_project(name, project):
    import zipfile
    PROJ_DIR.mkdir(exist_ok=True)
    items, missing = _gather_media(project)
    dest = _proj_path(name)
    tmp = dest.with_name(dest.name + ".tmp")
    with zipfile.ZipFile(tmp, "w", zipfile.ZIP_STORED, allowZip64=True) as z:
        z.writestr("project.json", json.dumps(project))
        for member, src in items:
            z.write(src, member)
        seeds = [(src, z.getinfo(member)) for member, src in items if member.startswith("media/video_")]
    os.replace(tmp, dest)
    for src, zi in seeds:
        _seed_media_cache(src, zi)
    return dest, missing


def _autosave_clear():
    shutil.rmtree(AUTO_DIR, ignore_errors=True)


def _autosave(project):
    """Keep the newest copy of the unsaved work (the files are hard-linked, so this is quick)."""
    (AUTO_DIR / "media").mkdir(parents=True, exist_ok=True)
    items, _missing = _gather_media(project)
    keep = set()
    for member, src in items:
        dst = AUTO_DIR / member
        keep.add(dst.name)
        try:
            if dst.exists() and dst.stat().st_size == os.path.getsize(src):
                continue
            if dst.exists():
                dst.unlink()
            try:
                os.link(src, dst)
            except OSError:
                shutil.copy2(src, dst)
        except OSError as e:
            print("Auto-save could not keep a file:", e)
    for f in (AUTO_DIR / "media").iterdir():
        if f.name not in keep:
            try:
                f.unlink()
            except OSError:
                pass
    project["autosaved"] = time.time()
    tmp = AUTO_DIR / "project.tmp"
    tmp.write_text(json.dumps(project), encoding="utf-8")
    os.replace(tmp, AUTO_DIR / "project.json")


def _autosave_info():
    p = AUTO_DIR / "project.json"
    if not p.exists():
        return {"exists": False}
    try:
        d = json.loads(p.read_text(encoding="utf-8"))
        return {"exists": True, "saved": d.get("autosaved"), "name": d.get("name") or "",
                "videos": len([v for v in (d.get("videos") or []) if v.get("member")]), "lines": int(d.get("ncues") or 0)}
    except Exception:
        return {"exists": False}


def _read_project(name):
    import zipfile
    if name == "__autosave__":
        return json.loads((AUTO_DIR / "project.json").read_text(encoding="utf-8"))
    with zipfile.ZipFile(_proj_path(name)) as z:
        return json.loads(z.read("project.json").decode("utf-8"))


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def _send(self, code, body, ctype="application/json"):
        data = body if isinstance(body, bytes) else body.encode("utf-8")
        try:
            self.send_response(code)
            self.send_header("Content-Type", ctype + "; charset=utf-8")
            self.send_header("Content-Length", str(len(data)))
            self.send_header("Cache-Control", "no-store")
            self.send_header("X-Lyrics-Studio-Version", APP_VERSION)
            self.end_headers()
            self.wfile.write(data)
        except (BrokenPipeError, ConnectionAbortedError, ConnectionResetError):
            self.close_connection = True

    def _read_to_temp(self, suffix):
        length = int(self.headers.get("Content-Length", 0))
        with tempfile.NamedTemporaryFile(delete=False, suffix=suffix) as f:
            remaining = length
            while remaining > 0:
                chunk = self.rfile.read(min(1 << 20, remaining))
                if not chunk:
                    break
                f.write(chunk)
                remaining -= len(chunk)
            return f.name

    def _send_file(self, query):
        """Stream a finished export back to the browser (only from OUT_DIR)."""
        try:
            raw = parse_qs(query).get("path", [""])[0]
            p = Path(raw).resolve()
            preview = p.parent == (CACHE_DIR / "export-preview").resolve() and re.fullmatch(r"[a-f0-9]{32}\.mp4", p.name)
            if (p.parent != OUT_DIR.resolve() and not preview) or not p.is_file():
                return self._send(404, "not found", "text/plain")
            if "dl=1" not in query:
                return self._stream_media(str(p), "no-store")
            self.send_response(200)
            self.send_header("Content-Type", "video/mp4")
            self.send_header("Content-Length", str(p.stat().st_size))
            if "dl=1" in query:
                self.send_header("Content-Disposition", f'attachment; filename="{p.name}"')
            self.end_headers()
            with open(p, "rb") as f:
                shutil.copyfileobj(f, self.wfile, 1 << 20)
        except (BrokenPipeError, ConnectionResetError):
            pass

    def _authed(self):
        """Without --share only this PC can connect. With it, other devices need the key."""
        if not SHARE["on"] or self.client_address[0] in ("127.0.0.1", "::1"):
            host = (self.headers.get("Host", "") or "").rsplit(":", 1)[0].strip("[]").lower()
            if not SHARE["on"] and host not in ("localhost", "127.0.0.1", "::1", ""):
                return False
            return True
        cookies = [c.strip() for c in self.headers.get("Cookie", "").split(";")]
        return f"ls_key={SHARE['key']}" in cookies

    def do_GET(self):
        path, _, query = self.path.partition("?")
        if SHARE["on"] and parse_qs(query).get("key", [""])[0] == SHARE["key"]:
            # Right key in the link: remember it in a cookie, then show the page.
            self.send_response(302)
            self.send_header("Set-Cookie", f"ls_key={SHARE['key']}; Path=/; HttpOnly; SameSite=Strict")
            self.send_header("Location", "/")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if not self._authed():
            return self._send(403, "Access key needed. Open the full link the host gave you.", "text/plain")
        if path in ("/", "/index.html"):
            self._send(200, PAGE.replace("__LOGO__", LOGO).replace("__GFONTLINK__", GFONT_LINK).replace("__GFONTLIST__", json.dumps(GOOGLE_FONTS)).replace("__VERSION__", APP_VERSION), "text/html")
        elif path == "/file":
            with _idle_lock:
                IDLE["busy"] += 1          # a download is not "idle"
            try:
                self._send_file(query)
            finally:
                with _idle_lock:
                    IDLE["busy"] -= 1
                    IDLE["last"] = time.time()
        elif path == "/ping":
            self._send(200, "lyrics-studio", "text/plain")
        elif path == "/diagnostics":
            self._send(200, json.dumps({"version": APP_VERSION, "packaged": bool(getattr(sys, "frozen", False)),
                                       "audio": "rust" if _native_audio() else "numpy",
                                       "ffmpeg": bool(find_ffmpeg())}))
        elif path == "/alive":
            now = time.time()
            HEART["t"] = now
            try:   # the page says how long the person has been inactive; any input resets the idle clock
                quiet = max(0.0, float(parse_qs(query).get("idle", ["0"])[0]))
            except ValueError:
                quiet = 0.0
            with _idle_lock:
                IDLE["last"] = max(IDLE["last"], now - quiet)
            self._send(200, json.dumps({"left": _idle_left(), "warn": IDLE_WARN}))
        elif path == "/progress":
            self._send(200, json.dumps({"frac": PROG["frac"], "stage": PROG["stage"], "on": PROG["on"]}))
        elif path == "/wave":
            self._wave(query)
        elif path == "/highlights":
            self._highlights("status", query)
        elif path == "/video-file":
            self._video_file(query)
        elif path == "/proxy":
            self._proxy_file(query)
        elif path == "/proxy-status":
            self._proxy_status(query)
        elif path == "/proxy-mode":
            self._proxy_mode(query)
        elif path == "/filmstrip":
            video = VIDEOS.get(parse_qs(query).get("id", [""])[0]) or {}
            try:
                out = video_filmstrip(video["path"], video.get("fp"))
                self._stream_media(str(out), "private, max-age=86400")
            except (KeyError, OSError, ValueError, IndexError, RuntimeError):
                self._send(404, "no filmstrip", "text/plain")
        elif path == "/vmedia":
            vid = re.sub(r"[^0-9a-zA-Z_-]", "", parse_qs(query).get("id", [""])[0])
            self._stream_media((VIDEOS.get(vid) or {}).get("path") or "", "private, max-age=3600")
        elif path == "/play-state":
            PLAY["t"] = time.time() if parse_qs(query).get("on", ["0"])[0] == "1" else 0.0
            self._send(200, "{}")
        elif path == "/gpu-info":
            self._send(200, json.dumps(gpu_report()))
        elif path == "/lib-list":
            self._lib_list(query)
        elif path == "/lib-thumb":
            self._lib_thumb(query)
        elif path == "/lib-meta":
            self._lib_meta(query)
        elif path == "/lib-clip":
            self._lib_clip(query)
        elif path == "/lyrics-search":
            self._lyrics_search(query)
        elif path == "/autosave-info":
            self._send(200, json.dumps(_autosave_info()))
        elif path == "/proj-list":
            self._proj_list()
        elif path == "/proj-media":
            with _idle_lock:
                IDLE["busy"] += 1          # opening a project is not "idle"
            try:
                self._proj_media(query)
            finally:
                with _idle_lock:
                    IDLE["busy"] -= 1
                    IDLE["last"] = time.time()
        else:
            self._send(404, "not found", "text/plain")

    def do_POST(self):
        if not self._authed():
            return self._send(403, json.dumps({"error": "Access key needed."}))
        route = {
            "/transcribe": self._transcribe,
            "/state": self._state,
            "/probe": self._probe,
            "/export": self._export,
            "/image": self._image,
            "/music": self._music,
            "/music-use": self._music_use,
            "/music-drop": self._music_drop,
            "/video-use": self._video_use,
            "/video-drop": self._video_drop,
            "/audio-from-video": self._audio_from_video,
            "/align": self._align,
            "/refine": self._refine,
            "/lyrics": self._lyrics,
            "/verify": self._verify,
            "/lib-folder": self._lib_folder,
            "/lib-delete": self._lib_delete,
            "/proj-save": self._proj_save,
            "/proj-open": self._proj_open,
            "/proj-rename": self._proj_rename,
            "/proj-attach": self._proj_attach,
            "/proj-delete": self._proj_delete,
            "/proj-upload": self._proj_upload,
        }.get(self.path)
        if self.path in ("/highlights", "/highlights-cancel"):
            return self._highlights("start" if self.path == "/highlights" else "cancel")
        if self.path == "/begin-export":
            if _EXPORT_LOCK.locked():
                return self._send(409, json.dumps({"error": "An export is already running."}))
            EXPORT_STOP.clear()
            self._send(200, json.dumps({"ok": True}))
            return
        if self.path in ("/autosave", "/autosave-clear"):
            # background safety copy: handled here so it never counts as "activity" for the idle timeout
            try:
                if self.path == "/autosave":
                    _autosave(_clean_project(self._json_body().get("project")))
                else:
                    _autosave_clear()
                self._send(200, json.dumps({"ok": True}))
            except Exception as e:
                self._send(500, json.dumps({"error": str(e)}))
            return
        if self.path == "/cancel":
            EXPORT_STOP.set()
            self._send(200, json.dumps({"ok": True}))
            return
        if self.path == "/quit":
            # The custom header makes other websites unable to trigger this from the browser.
            if self.headers.get("X-Quit") != "1":
                return self._send(403, json.dumps({"error": "Not allowed."}))
            self._send(200, json.dumps({"ok": True}))
            threading.Thread(target=lambda: (time.sleep(0.4), _stop_server("closed from the page")),
                             daemon=True).start()
            return
        if self.path in ("/update", "/update-rollback"):
            # Only from this PC, never while sharing, and the custom header stops other websites from calling it.
            if (self.headers.get("X-Update") != "1" or SHARE["on"]
                    or self.client_address[0] not in ("127.0.0.1", "::1")):
                return self._send(403, json.dumps({"error": "Updating is only allowed from this PC (and not while sharing)."}))
            if PROG["on"] or _EXPORT_LOCK.locked():
                return self._send(409, json.dumps({"error": "An export is running. Wait for it to finish, then update."}))
            try:
                if self.path == "/update":
                    n = int(self.headers.get("Content-Length", 0))
                    if n <= 0 or n > 8 * 1024 * 1024:
                        return self._send(400, json.dumps({"error": "That file is empty or far too big to be app.py."}))
                    data = self.rfile.read(n)
                    ok, info = _check_update_source(data)
                    if not ok:
                        return self._send(400, json.dumps({"error": info}))
                    _install_update(data)
                else:
                    info = _rollback_update()
                self._send(200, json.dumps({"ok": True, "version": info}))
                threading.Thread(target=_restart_soon, daemon=True).start()
            except Exception as e:
                self._send(500, json.dumps({"error": f"Update failed: {e}"}))
            return
        if not route:
            return self._send(404, "{}")
        with _idle_lock:
            IDLE["busy"] += 1              # transcribing / exporting / uploading never counts as idle
        try:
            route()
        finally:
            with _idle_lock:
                IDLE["busy"] -= 1
                IDLE["last"] = time.time()

    def _highlights(self, action, query=""):
        global HIGHLIGHT_JOB
        if self.client_address[0] not in ("127.0.0.1", "::1"):
            return self._send(403, json.dumps({"error": "Highlight analysis runs on this PC only."}))
        try:
            if action == "start":
                body = self._json_body(limit=1 << 20)
                inputs = body["clips"]
                sensitivity = float(body["sensitivity"])
                if not (1 <= len(inputs) <= 512 and 0 <= sensitivity <= 100):
                    raise ValueError("Select between 1 and 512 clips and use a valid sensitivity.")
                clips = []
                for item in inputs:
                    source = VIDEOS.get(item["vid"])
                    if not source or not os.path.isfile(source.get("path") or ""):
                        raise ValueError("A video is unavailable. Wait for import to finish or reopen it.")
                    a, b = float(item["a"]), float(item["b"])
                    if not 0 <= a < b <= 7 * 86400:
                        raise ValueError("A clip has invalid in/out points.")
                    slow = []
                    for start, end, speed in item.get("slow", []):
                        start, end, speed = float(start), float(end), float(speed)
                        if not (0 <= start < end <= b - a + 0.001 and 0 < speed <= 1):
                            raise ValueError("A slow-motion range is invalid.")
                        slow.append((start, end, speed))
                    clips.append((source, a, b, slow))
                with _highlight_lock:
                    if HIGHLIGHT_JOB and HIGHLIGHT_JOB["state"] == "running":
                        return self._send(409, json.dumps({"error": "Highlight analysis is already running."}))
                    job = {"id": uuid.uuid4().hex, "state": "running", "progress": 0, "stop": threading.Event()}
                    HIGHLIGHT_JOB = job
                    threading.Thread(target=_run_highlights, args=(job, clips, sensitivity)).start()
                return self._send(200, json.dumps({"id": job["id"]}))
            ident = (self._json_body(limit=1024).get("id") if action == "cancel"
                     else parse_qs(query).get("id", [""])[0])
            job = HIGHLIGHT_JOB
            if not job or job["id"] != ident:
                return self._send(404, json.dumps({"error": "This highlight analysis is no longer available."}))
            if action == "cancel":
                job["stop"].set()
            return self._send(200, json.dumps({k: v for k, v in job.copy().items() if k != "stop"}))
        except (ValueError, TypeError, KeyError) as exc:
            return self._send(400, json.dumps({"error": str(exc)}))


    def _wave(self, query):
        """Loudness peaks of the loaded video / music audio, for the timeline waveform."""
        try:
            q = parse_qs(query)
            if q.get("source", ["video"])[0] == "music":
                src = MUSICS.get(q.get("id", [""])[0]) or MUSIC
            else:
                src = VIDEOS.get(q.get("id", [""])[0]) or VIDEO
            pcm = src.get("pcm")
            cached = src.get("wave")
            if cached is not None and cached[0] is pcm:
                return self._send(200, cached[1])
            payload = json.dumps(waveform_data(pcm), separators=(",", ":")).encode("utf-8")
            if pcm is not None and src.get("pcm") is pcm:
                src["wave"] = (pcm, payload)
            self._send(200, payload)
        except Exception as e:
            self._send(500, json.dumps({"error": str(e)}))

    def _lyrics_search(self, query):
        """Search LRCLIB for track metadata and lyrics used only for user-requested comparison."""
        try:
            params = parse_qs(query)
            title = (params.get("title", [""])[0] or "").strip()[:160]
            artist = (params.get("artist", [""])[0] or "").strip()[:160]
            if not title and not artist:
                return self._send(400, json.dumps({"error": "Enter a song title or artist."}))
            self._send(200, json.dumps({"results": lrclib_search(" ".join(x for x in (artist, title) if x))}))
        except Exception as e:
            self._send(502, json.dumps({"error": "Online lyric search failed: " + str(e)[:180]}))

    def _verify(self):
        """Check lines that already exist against published lyrics found online."""
        try:
            n = int(self.headers.get("Content-Length", 0))
            data = json.loads(self.rfile.read(n).decode("utf-8"))
            cues = data.get("cues", [])
            # Which lines to check: the ones the page names, every line (Shift-click), or by default
            # only the lines rated Low (lines with no rating count as unsure).
            if isinstance(data.get("only"), list):
                need = {int(i) for i in data["only"]
                        if isinstance(i, (int, float)) and 0 <= int(i) < len(cues)}
            elif data.get("all"):
                need = set(range(len(cues)))
            else:
                need = review_set(cues)
            if not need:
                return self._send(200, json.dumps({
                    "cues": cues, "fixed": 0, "missed": 0, "checked": 0,
                    "note": "No line is rated Low, so nothing needed checking. "}))
            songs = parse_songs(json.dumps(data.get("songs", [])))
            if not songs:
                songs = songs_from_name(MUSIC.get("name") or VIDEO.get("name") or "")
            if not songs:
                return self._send(400, json.dumps({"error": "Type the song title (and artist) in 'Search published lyrics online' first."}))
            heard = [w for c in sorted(cues, key=lambda c: float(c.get("start", 0) or 0)) for w in str(c.get("text", "")).split()]
            sheets, report = online_sheets(songs, heard)
            combined = join_sheets(str(data.get("text", ""))[:200000], *sheets)
            if not sheets or not lyric_words(combined):
                out = [dict(c, chk="unmatched") if i in need else c for i, c in enumerate(cues)]
                return self._send(200, json.dumps({"cues": out, "fixed": 0, "missed": 0, "checked": len(need),
                                                   "note": online_note(report) or "No lyrics found. "}))
            out, fixed, missed = lyrics_fix_cues(cues, combined, only=need)
            self._send(200, json.dumps({"cues": out, "fixed": fixed, "missed": missed, "checked": len(need),
                                        "note": online_note(report)}))
        except Exception as e:
            self._send(500, json.dumps({"error": str(e)}))

    def _transcribe(self):
        try:
            model = self.headers.get("X-Model", "small")
            lang = self.headers.get("X-Lang", "auto")
            vocals = self.headers.get("X-Vocals", "0") == "1"
            prompt = unquote(self.headers.get("X-Prompt", ""))
            chunk = self.headers.get("X-Chunk", "impact")
            if chunk not in ("line", "impact", "word"):
                chunk = "impact"
            try:
                lead = max(0.0, min(0.5, float(self.headers.get("X-Lead", "0.08"))))
            except ValueError:
                lead = 0.08
            source = self.headers.get("X-Source", "upload")
            reuse = source in ("video", "music")
            if reuse:
                # Use the file already chosen in the editor (the song or the video's audio).
                src = MUSIC if source == "music" else VIDEO
                if not src.get("path") or not os.path.exists(src["path"]):
                    raise RuntimeError(f"Choose the {source} again, then try once more.")
                tmp, pcm, name = src["path"], src.get("pcm"), src.get("name", source)
            else:
                name = unquote(self.headers.get("X-Filename", "audio"))
                tmp, pcm = self._read_to_temp(Path(name).suffix or ".audio"), None
            try:
                try:
                    span = (float(self.headers.get("X-From", "")), float(self.headers.get("X-To", "")))
                except ValueError:
                    span = None
                srt, txt, cues, detected, note, online = transcribe(
                    tmp, model, lang, vocals, prompt, pcm, chunk, lead,
                    self.headers.get("X-Snap", "1") == "1", span, LYRICS["text"],
                    parse_songs(unquote(self.headers.get("X-Songs", ""))),
                    self.headers.get("X-Verify", "0") == "1", name)
            finally:
                if not reuse:
                    os.unlink(tmp)
            base = Path(name).stem
            (OUT_DIR / f"{base}.srt").write_text(srt, encoding="utf-8")
            (OUT_DIR / f"{base}.txt").write_text(txt, encoding="utf-8")
            self._send(200, json.dumps({
                "cues": cues, "base": base, "language": detected,
                "note": note, "folder": str(OUT_DIR), "online": online,
            }))
        except ImportError:
            self._send(500, json.dumps({"error": "Speech recognition requires the Speech ZIP next to this editor or a Python installation with faster-whisper."}))
        except Exception as e:
            self._send(500, json.dumps({"error": str(e)}))

    def _keep_upload(self, store, dflt, respond=True):
        """Receive a video / song once, keep it, and check its audio track."""
        try:
            name = unquote(self.headers.get("X-Filename", dflt))
            tmp = self._read_to_temp(Path(name).suffix or Path(dflt).suffix)
            old = store.get("path")
            store.clear()
            store.update(path=tmp, name=name, pcm=None)
            if old and old != tmp:
                try:
                    os.unlink(old)
                except OSError:
                    pass
            info, store["pcm"], store["fp"] = probe_audio_cached(tmp)
            store["info"] = info
            if respond:
                self._send(200, json.dumps(info))
        except Exception as e:
            store.clear()
            self._send(500, json.dumps({"error": str(e)}))

    def _probe(self):
        """Receive one video. Every video gets an id and is kept as its own file (its own clip)."""
        vid = re.sub(r"[^0-9a-zA-Z_-]", "", self.headers.get("X-Vid", "")) or "main"
        store = {}
        self._keep_upload(store, "video.mp4", respond=False)
        if not store.get("path"):
            return
        old = VIDEOS.get(vid)
        VIDEOS[vid] = store
        if old and old.get("path") and old["path"] != store["path"] and not old.get("keep"):
            try:
                os.unlink(old["path"])
            except OSError:
                pass
        VIDEO.clear()
        VIDEO.update(store)
        if not VIDEO_NAMES.get("first") or len(VIDEOS) == 1:
            VIDEO_NAMES["first"] = store.get("name", "")
        w, h, dur = media_size_duration(store["path"])
        store["info"].update(source_width=w, source_height=h, source_duration=dur)
        start_proxy(vid, store["path"], store.get("fp"))       # in the background: the preview switches to it when it is ready
        self._send(200, json.dumps(dict(store.get("info") or {}, id=vid)))

    def _video_use(self):
        """Pick which video the lyrics-from-sound / auto-match / refine tools work on."""
        try:
            n = int(self.headers.get("Content-Length", 0))
            data = json.loads(self.rfile.read(n).decode("utf-8") or "{}")
            m = VIDEOS.get(data.get("id"))
            if not m:
                return self._send(404, json.dumps({"error": "That video is not loaded any more."}))
            VIDEO.clear()
            VIDEO.update(m)
            self._send(200, "{}")
        except Exception as e:
            self._send(500, json.dumps({"error": str(e)}))

    def _audio_from_video(self):
        """Pull the sound out of one video as an mp3, so it can live on its own song track."""
        try:
            n = int(self.headers.get("Content-Length", 0))
            data = json.loads(self.rfile.read(n).decode("utf-8") or "{}")
            m = VIDEOS.get(data.get("id"))
            if not m or not m.get("path") or not os.path.exists(m["path"]):
                return self._send(404, json.dumps({"error": "That video is not on the server any more."}))
            ff = find_ffmpeg()
            if not ff:
                return self._send(500, json.dumps({"error": "ffmpeg was not found."}))
            fd, out = tempfile.mkstemp(suffix=".mp3")
            os.close(fd)
            try:
                res = run_ff([ff, "-y", "-i", str(m["path"]), "-vn", "-map", "0:a:0", "-c:a", "libmp3lame",
                              "-q:a", "2", out])
                if res.returncode != 0 or os.path.getsize(out) < 1000:
                    return self._send(500, json.dumps({"error": "That video has no sound to split off."}))
                with open(out, "rb") as f:
                    body = f.read()
            finally:
                try:
                    os.unlink(out)
                except OSError:
                    pass
            self._send(200, body, "audio/mpeg")
        except Exception as e:
            self._send(500, json.dumps({"error": str(e)}))

    def _video_drop(self):
        """Forget one video (or all of them, when a new project is started)."""
        try:
            n = int(self.headers.get("Content-Length", 0))
            data = json.loads(self.rfile.read(n).decode("utf-8") or "{}")
            ids = list(VIDEOS) if data.get("all") else [data.get("id")]
            for i in ids:
                drop_proxy(i, grace=30)
                m = VIDEOS.pop(i, None)
                if m and m.get("path"):
                    try:
                        if not m.get("keep"):
                            os.unlink(m["path"])
                    except OSError:
                        pass
                    if VIDEO.get("path") == m["path"]:
                        VIDEO.clear()
            if VIDEOS and not VIDEO:
                VIDEO.update(next(iter(VIDEOS.values())))
            if not VIDEOS:
                VIDEO_NAMES.clear()
            self._send(200, "{}")
        except Exception as e:
            self._send(500, json.dumps({"error": str(e)}))

    def _music(self):
        """Add one more song. Every song gets an id; the newest becomes the one the editor works on."""
        tid = re.sub(r"[^0-9a-zA-Z_-]", "", self.headers.get("X-Track", "")) or uuid.uuid4().hex[:12]
        store = {}
        self._keep_upload(store, "music.mp3", respond=False)
        if not store.get("path"):
            return
        old = MUSICS.get(tid)
        MUSICS[tid] = store
        if old and old.get("path") and old["path"] != store["path"]:
            try:
                os.unlink(old["path"])
            except OSError:
                pass
        MUSIC.clear()
        MUSIC.update(store)
        info = dict(store.get("info") or {}, id=tid)
        self._send(200, json.dumps(info))

    def _music_use(self):
        """Pick which song the Auto-match / lyrics / wave tools work on."""
        try:
            n = int(self.headers.get("Content-Length", 0))
            data = json.loads(self.rfile.read(n).decode("utf-8") or "{}")
            m = MUSICS.get(data.get("id"))
            if not m:
                return self._send(404, json.dumps({"error": "That song is not loaded any more."}))
            MUSIC.clear()
            MUSIC.update(m)
            self._send(200, "{}")
        except Exception as e:
            self._send(500, json.dumps({"error": str(e)}))

    def _music_drop(self):
        """Remove one song."""
        try:
            n = int(self.headers.get("Content-Length", 0))
            data = json.loads(self.rfile.read(n).decode("utf-8") or "{}")
            m = MUSICS.pop(data.get("id"), None)
            if m and m.get("path"):
                try:
                    os.unlink(m["path"])
                except OSError:
                    pass
            if m and MUSIC.get("path") == m.get("path"):
                MUSIC.clear()
                if MUSICS:
                    MUSIC.update(next(iter(MUSICS.values())))
            self._send(200, "{}")
        except Exception as e:
            self._send(500, json.dumps({"error": str(e)}))

    def _video_file(self, query):
        """Stream the (joined) video back to the preview, with seeking support."""
        self._stream_media(VIDEO.get("path") or "", "no-store")

    def _proxy_file(self, query):
        """Stream the light preview copy of one video (see start_proxy)."""
        vid = re.sub(r"[^0-9a-zA-Z_-]", "", parse_qs(query).get("id", [""])[0])
        info = PROXIES.get(vid)
        if not info or info.get("state") != "ready" or not info.get("path"):
            return self._send(404, "not found", "text/plain")
        self._stream_media(info["path"], "private, max-age=3600")

    def _proxy_mode(self, query):
        q = parse_qs(query)
        vid = re.sub(r"[^0-9a-zA-Z_-]", "", q.get("id", [""])[0])
        profile = "lite" if q.get("profile", ["hq"])[0] == "lite" else "hq"
        source = VIDEOS.get(vid)
        if not source or not source.get("path"):
            return self._send(404, json.dumps({"state": "none"}))
        start_proxy(vid, source["path"], source.get("fp"), profile)
        return self._proxy_status("id=" + vid)

    def _proxy_status(self, query):
        vid = re.sub(r"[^0-9a-zA-Z_-]", "", parse_qs(query).get("id", [""])[0])
        info = PROXIES.get(vid)
        if not info:
            return self._send(200, json.dumps({"state": "none"}))
        out = {"state": info["state"], "profile": info.get("profile", "hq")}
        if info["state"] == "ready" and info.get("path"):
            try:
                out["url"] = "/proxy?id=%s&v=%d" % (vid, int(os.path.getmtime(info["path"])))
            except OSError:
                out = {"state": "error"}
        self._send(200, json.dumps(out))

    def _lib_list(self, query):
        q = parse_qs(query)
        if q.get("rescan", [""])[0] == "1" or not LIB["folder"]:
            lib_load()
        try:
            import send2trash  # noqa: F401
            trash = True
        except ImportError:
            trash = False
        self._send(200, json.dumps({"folder": LIB["folder"], "items": lib_scan(), "pending": LIB["pending"],
                                    "trash": trash}))

    def _lib_id(self, query):
        cid = re.sub(r"[^0-9a-f]", "", parse_qs(query).get("id", [""])[0])
        if cid not in LIB["files"]:
            lib_scan()
        return cid

    def _lib_thumb(self, query):
        out = lib_thumb(self._lib_id(query))
        if not out:
            return self._send(404, "no thumbnail", "text/plain")
        data = out.read_bytes()
        self.send_response(200)
        self.send_header("Content-Type", "image/jpeg")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "private, max-age=86400")
        self.end_headers()
        self.wfile.write(data)

    def _lib_meta(self, query):
        m = lib_meta(self._lib_id(query))
        self._send(200 if m else 404, json.dumps(m or {}))

    def _lib_clip(self, query):
        """Stream one Medal clip (only files the scan found inside the chosen folder)."""
        fp = LIB["files"].get(self._lib_id(query))
        if not fp:
            return self._send(404, "not found", "text/plain")
        root = Path(LIB["folder"]).resolve()
        try:
            fp.resolve().relative_to(root)
        except ValueError:
            return self._send(404, "not found", "text/plain")
        if parse_qs(query).get("preview") == ["1"]:
            try:
                fp = lib_hover_video(fp)
            except (OSError, RuntimeError, subprocess.SubprocessError):
                return self._send(422, "Cannot decode this clip preview.", "text/plain")
        self._stream_media(str(fp), "private, max-age=600")

    def _lib_delete(self):
        try:
            n = int(self.headers.get("Content-Length", 0))
            data = json.loads(self.rfile.read(n).decode("utf-8") or "{}")
            cid = re.sub(r"[^0-9a-f]", "", str(data.get("id", "")))
            how = lib_delete(cid)
            self._send(200, json.dumps({"ok": True, "how": how}))
        except Exception as e:
            self._send(400, json.dumps({"error": str(e)}))

    def _lib_folder(self):
        try:
            n = int(self.headers.get("Content-Length", 0))
            data = json.loads(self.rfile.read(n).decode("utf-8") or "{}")
            lib_set_folder(data.get("folder", ""))
            self._send(200, json.dumps({"ok": True, "folder": LIB["folder"]}))
        except Exception as e:
            self._send(400, json.dumps({"error": str(e)}))

    def _stream_media(self, path, cache):
        """Send a video file with HTTP Range support (needed for seeking in the browser's player)."""
        try:
            p = Path(path or "")
            if not p.is_file():
                return self._send(404, "not found", "text/plain")
            size = p.stat().st_size
            start, end = 0, size - 1
            rng = self.headers.get("Range", "")
            m = re.match(r"bytes=(\d*)-(\d*)", rng)
            if m and (m.group(1) or m.group(2)):
                if m.group(1):
                    start = int(m.group(1))
                    end = int(m.group(2)) if m.group(2) else size - 1
                else:
                    start = max(0, size - int(m.group(2)))
                end = min(end, size - 1)
                if start > end:
                    self.send_response(416)
                    self.send_header("Content-Range", f"bytes */{size}")
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                self.send_response(206)
                self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
            else:
                self.send_response(200)
            import mimetypes
            self.send_header("Content-Type", mimetypes.guess_type(str(p))[0] or "video/mp4")
            self.send_header("Accept-Ranges", "bytes")
            self.send_header("Content-Length", str(end - start + 1))
            self.send_header("Cache-Control", cache)
            self.end_headers()
            with open(p, "rb") as f:
                f.seek(start)
                left = end - start + 1
                while left > 0:
                    chunk = f.read(min(1 << 20, left))
                    if not chunk:
                        break
                    self.wfile.write(chunk)
                    left -= len(chunk)
        except (ConnectionError, TimeoutError):
            pass        # the player closed the connection (it does that on every seek)

    def _align(self):
        """Work out where the song starts inside the video's own audio."""
        try:
            vsrc = VIDEOS.get(self.headers.get("X-Vid", "")) or VIDEO
            track = self.headers.get("X-Track", "")
            msrc = MUSICS.get(track, {}) if track else MUSIC
            if msrc.get("pcm") is None or vsrc.get("pcm") is None:
                return self._send(200, json.dumps({"ok": False, "reason": "need both"}))
            delta, score = align_offset(vsrc["pcm"], msrc["pcm"])
            self._send(200, json.dumps({"ok": score >= 8.0, "delta": round(delta, 3),
                                        "score": round(score, 1)}))
        except Exception as e:
            self._send(500, json.dumps({"error": str(e)}))

    def _lyrics(self):
        """Keep the pasted full lyrics; when lines are sent along, correct them against the lyrics."""
        try:
            n = int(self.headers.get("Content-Length", 0))
            data = json.loads(self.rfile.read(n).decode("utf-8"))
            LYRICS["text"] = str(data.get("text", ""))[:200000]
            if "cues" in data:
                out, fixed, missed = lyrics_fix_cues(data["cues"], LYRICS["text"])
                return self._send(200, json.dumps({"cues": out, "fixed": fixed, "missed": missed}))
            self._send(200, "{}")
        except Exception as e:
            self._send(500, json.dumps({"error": str(e)}))

    def _refine(self):
        """Snap the start of each lyric line to the real onset in the audio."""
        try:
            n = int(self.headers.get("Content-Length", 0))
            data = json.loads(self.rfile.read(n).decode("utf-8"))
            src = MUSIC if data.get("source") == "music" else VIDEO
            pcm = src.get("pcm")
            if pcm is None:
                return self._send(400, json.dumps({"error": "There is no audio loaded to snap to."}))
            out, moved, avg = refine_cues(data.get("cues", []), pcm)
            self._send(200, json.dumps({"cues": out, "moved": moved, "avg": avg}))
        except Exception as e:
            self._send(500, json.dumps({"error": str(e)}))

    def _image(self):
        """Receive an image added in the editor and keep it for the export."""
        try:
            name = unquote(self.headers.get("X-Filename", "image.png"))
            ext = Path(name).suffix.lower()
            if ext not in (".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp"):
                ext = ".png"
            tmp = self._read_to_temp(ext)
            iid = uuid.uuid4().hex
            dest = IMG_DIR / f"{iid}{ext}"
            shutil.move(tmp, dest)
            IMAGES[iid] = str(dest)
            self._send(200, json.dumps({"id": iid}))
        except Exception as e:
            self._send(500, json.dumps({"error": str(e)}))

    def _json_body(self, limit=256 << 20):
        n = int(self.headers.get("Content-Length", 0))
        if n > limit:
            raise ValueError("That is too big.")
        return json.loads(self.rfile.read(n).decode("utf-8") or "{}")

    def _proj_save(self):
        try:
            d = self._json_body()
            project = _clean_project(d.get("project"))
            dest, missing = _save_project(d.get("name"), project)
            _autosave_clear()
            self._send(200, json.dumps({"ok": True, "name": dest.stem, "path": str(dest),
                                        "size": dest.stat().st_size, "missing": missing}))
        except Exception as e:
            self._send(500, json.dumps({"error": "Could not save the project: " + str(e)}))

    def _proj_list(self):
        out = []
        if PROJ_DIR.exists():
            for f in PROJ_DIR.glob("*" + PROJ_EXT):
                try:
                    st = f.stat()
                    out.append({"name": f.stem, "mtime": st.st_mtime, "size": st.st_size})
                except OSError:
                    pass
        out.sort(key=lambda x: -x["mtime"])
        self._send(200, json.dumps({"items": out, "folder": str(PROJ_DIR)}))

    def _proj_open(self):
        try:
            name = str(self._json_body().get("name") or "")
            self._send(200, json.dumps({"project": _read_project(name)}))
        except Exception as e:
            self._send(404, json.dumps({"error": "Could not open that project: " + str(e)}))

    def _proj_attach(self):
        """Open a video from a project WITHOUT sending it through the browser: the server takes the file straight
        from the project (pulled out once, then reused), checks its audio from the cache and finds / starts its
        preview copy. Only a small answer goes back; the browser plays the file from /vmedia."""
        try:
            d = self._json_body()
            name = str(d.get("proj") or "")
            member = str(d.get("member") or "").replace("\\", "/")
            if not member.startswith("media/") or ".." in member:
                return self._send(400, json.dumps({"error": "bad request"}))
            vid = re.sub(r"[^0-9a-zA-Z_-]", "", str(d.get("id") or "")) or uuid.uuid4().hex[:12]
            with _idle_lock:
                IDLE["busy"] += 1
            try:
                path = _project_media_file(name, member)
                info, pcm, fp = probe_audio_cached(str(path))
                store = {"path": str(path), "name": str(d.get("name") or Path(member).name), "pcm": pcm,
                         "info": info, "fp": fp, "keep": True}
                old = VIDEOS.get(vid)
                VIDEOS[vid] = store
                if old and old.get("path") and old["path"] != store["path"] and not old.get("keep"):
                    try:
                        os.unlink(old["path"])
                    except OSError:
                        pass
                VIDEO.clear()
                VIDEO.update(store)
                if not VIDEO_NAMES.get("first") or len(VIDEOS) == 1:
                    VIDEO_NAMES["first"] = store["name"]
                start_proxy(vid, store["path"], fp)
            finally:
                with _idle_lock:
                    IDLE["busy"] -= 1
                    IDLE["last"] = time.time()
            px = PROXIES.get(vid) or {}
            w, h, dur = media_size_duration(store["path"])
            info = dict(info, source_width=w, source_height=h, source_duration=dur)
            out = {"id": vid, "info": info, "url": "/vmedia?id=%s&v=%s" % (vid, fp or "0"), "px": None}
            if px.get("state") == "ready" and px.get("path"):
                out["px"] = "/proxy?id=%s&v=%d" % (vid, int(os.path.getmtime(px["path"])))
            self._send(200, json.dumps(out))
        except Exception as e:
            self._send(500, json.dumps({"error": str(e)}))

    def _proj_media(self, query):
        """Stream one video / song / image out of a project (or out of the auto-save)."""
        import zipfile
        import mimetypes
        try:
            q = parse_qs(query)
            name = q.get("proj", [""])[0]
            member = q.get("m", [""])[0].replace("\\", "/")
            if not member.startswith("media/") or ".." in member:
                return self._send(400, "bad request", "text/plain")
            ctype = mimetypes.guess_type(member)[0] or "application/octet-stream"
            if name == "__autosave__":
                p = AUTO_DIR / member
                if not p.is_file():
                    return self._send(404, "not found", "text/plain")
                size, opener = p.stat().st_size, (lambda: open(p, "rb"))
            else:
                z = zipfile.ZipFile(_proj_path(name))
                size, opener = z.getinfo(member).file_size, (lambda: z.open(member))
            self.send_response(200)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(size))
            self.end_headers()
            with opener() as f:
                shutil.copyfileobj(f, self.wfile, 1 << 20)
        except (BrokenPipeError, ConnectionResetError):
            pass
        except Exception:
            try:
                self._send(404, "not found", "text/plain")
            except Exception:
                pass

    def _proj_rename(self):
        """Rename a saved project atomically, preserving its bundled media.

        A .lyricsproj is a self-contained ZIP and can be renamed without unpacking
        or rewriting potentially large video files. The file name is the canonical
        project name; the in-editor project name is refreshed when opening it.
        """
        try:
            data = self._json_body(limit=16 << 10)
            old_raw, new_raw = str(data.get("old") or "").strip(), str(data.get("new") or "").strip()
            if not old_raw or not new_raw or not new_raw.strip(" ."):
                return self._send(400, json.dumps({"error": "Enter a project name."}))
            old, new = _proj_name(old_raw), _proj_name(new_raw)
            src, dst = _proj_path(old), _proj_path(new)
            if not src.is_file():
                return self._send(404, json.dumps({"error": "Project not found."}))
            if src != dst and dst.exists():
                return self._send(409, json.dumps({"error": "A project with that name already exists."}))
            if src != dst:
                src.rename(dst)
            self._send(200, json.dumps({"ok": True, "name": dst.stem}))
        except Exception as e:
            self._send(500, json.dumps({"error": "Could not rename project: " + str(e)}))

    def _proj_delete(self):
        try:
            p = _proj_path(self._json_body().get("name"))
            if p.exists():
                try:
                    from send2trash import send2trash
                    send2trash(str(p))
                except Exception:
                    p.unlink()
            self._send(200, json.dumps({"ok": True}))
        except Exception as e:
            self._send(500, json.dumps({"error": str(e)}))

    def _proj_upload(self):
        """'Open a .lyricsproj file...': copy the chosen file into the projects folder."""
        import zipfile
        tmp = None
        try:
            fname = unquote(self.headers.get("X-Filename", "project" + PROJ_EXT))
            tmp = self._read_to_temp(PROJ_EXT)
            with zipfile.ZipFile(tmp) as z:
                z.getinfo("project.json")
            PROJ_DIR.mkdir(exist_ok=True)
            base = _proj_name(Path(fname).stem)
            dest, n = _proj_path(base), 2
            while dest.exists():
                dest = _proj_path("%s (%d)" % (base, n))
                n += 1
            shutil.move(tmp, dest)
            tmp = None
            self._send(200, json.dumps({"ok": True, "name": dest.stem}))
        except Exception:
            self._send(400, json.dumps({"error": "That is not a Sl-Envy project file."}))
        finally:
            if tmp:
                try:
                    os.unlink(tmp)
                except OSError:
                    pass

    def _state(self):
        try:
            n = int(self.headers.get("Content-Length", 0))
            data = json.loads(self.rfile.read(n).decode("utf-8"))
            STATE.clear()
            STATE.update(data)
            self._send(200, "{}")
        except Exception as e:
            self._send(500, json.dumps({"error": str(e)}))

    def _timeline_video(self, vitems, size, slows=None, end_at=None):
        """The picture for the export: the clips on the timeline (trimmed, in order, black where there is
        empty space) as one file. Returns (path to use, temporary file to delete afterwards or None)."""
        paths, items = {}, []
        for it in vitems:
            m = VIDEOS.get(it.get("vid"))
            if not m or not m.get("path") or not os.path.exists(m["path"]):
                raise RuntimeError("One of the videos on the timeline is not on the server (it may still be "
                                   "uploading). Wait a moment and try again, or add that video again.")
            paths[it["vid"]] = m["path"]
            items.append({"uid": int(it.get("uid") or 0), "vid": it["vid"],
                          "a": float(it.get("a") or 0), "b": float(it.get("b") or 0),
                          "at": float(it.get("at") or 0), "track": _num(it, "track", 0),
                          "fi": _num(it, "fi", 0), "fo": _num(it, "fo", 0),
                          "mute": bool(it.get("mute"))})
        items = video_layer_segments(items)
        if not items:
            raise RuntimeError("There is no video on the timeline.")
        items.sort(key=lambda i: i["at"])
        first = items[0]
        fps = media_info(paths[first["vid"]])[0] or Fraction(30)
        use_slow = any(_clip_slows(i, slows, float(fps)) for i in items)
        first_end = float(first["at"]) + float(first["b"]) - float(first["a"])
        if (not use_slow and (end_at is None or end_at <= first_end + 0.02)
                and len(items) == 1 and abs(first["at"]) < 0.03 and abs(first["a"]) < 0.03
                and first["fi"] <= 0 and first["fo"] <= 0 and not first["mute"] and not STATE.get("canvas")):
            _, _, dur = media_size_duration(paths[first["vid"]])
            if dur and abs(first["b"] - dur) < 0.1:
                return paths[first["vid"]], []      # one whole video: use the file as it is
        total = max(max(i["at"] + i["b"] - i["a"] for i in items), float(end_at or 0))
        PROG.update(base=0.0, scale=0.3)
        prog_set(0.0, "Putting the videos together" + (" (with slow motion)" if use_slow else ""))
        out, _ = compose_program(items, paths, size, fps, lambda sec: prog_set(sec / max(total, 1.0)), slows=slows,
                                 slow_mode=str(STATE.get("slowMode") or "flow"), fill=bool(STATE.get("fill")),
                                 end_at=end_at)
        PROG.update(base=0.3, scale=0.7)
        prog_set(0.0, "Rendering video")
        return out, [out]

    def _export(self):
        acquired = _EXPORT_LOCK.acquire(blocking=False)
        if not acquired:
            return self._send(409, json.dumps({"error": "An export is already running."}))
        preview = self.headers.get("X-Render-Preview") == "1"
        out = None
        complete = False
        try:
            PROG.update(frac=0.0, stage="Preparing", on=True, base=0.0, scale=1.0)
            del FONT_FAILED[:]
            with_lyrics = self.headers.get("X-Lyrics", "1") == "1"
            use_fx = self.headers.get("X-Effects", "1") == "1"
            if not use_fx and _num(STATE.get("style", {}), "mbAngle", 0) > 0:
                raise RuntimeError("Motion blur is on, but Include video effects is unchecked in Export. Check it and export again.")
            use_edits = self.headers.get("X-Edits", "1") == "1"
            encoder = self.headers.get("X-Encoder", "auto")
            quality = self.headers.get("X-Quality", "max")
            EXPORT_OPT.update(mult=1.0, mbps=None, cq=None, gop=None, abr="256k", ar=None)
            try:
                EXPORT_OPT["mult"] = max(1.0, min(4.0, float(self.headers.get("X-Bitrate", "1") or 1)))
            except ValueError:
                EXPORT_OPT["mult"] = 1.0
            try:
                want_h = int(self.headers.get("X-OutHeight", "0") or 0)
            except ValueError:
                want_h = 0
            if with_lyrics and not STATE.get("cues"):
                raise RuntimeError("Nothing to export yet. Make or load the lyrics first.")
            name = unquote(self.headers.get("X-Filename", "video.mp4"))
            vitems = STATE.get("vitems") or []
            duration = max(_num(STATE, "duration", 0), _music_timeline_end(STATE.get("music")))
            made = []        # temporary files built from the clips (deleted again afterwards)
            if vitems:
                saved, tmp = True, None       # the picture comes from the clips on the timeline
            else:
                saved = (self.headers.get("X-Saved") == "1" and VIDEO.get("path")
                         and os.path.exists(VIDEO["path"]))
                tmp = VIDEO["path"] if saved else self._read_to_temp(Path(name).suffix or ".mp4")
            try:
                w = int(STATE.get("width") or 0)
                h = int(STATE.get("height") or 0)
                if vitems and not STATE.get("canvas"):
                    # "Same as the editor": use the first clip's real size. A missing/zero size from the page used to fall
                    # back to 1920x1080, which letterboxed ultrawide clips with black bars the preview never showed.
                    try:
                        _lead = min(vitems, key=lambda i: float(i.get("at") or 0))
                        _p = (VIDEOS.get(_lead.get("vid")) or {}).get("path")
                        _mw, _mh, _ = media_size_duration(_p) if _p else (0, 0, 0)
                        if _mw and _mh:
                            w, h = _mw, _mh
                    except Exception:
                        pass
                w, h = (w or 1920), (h or 1080)
                if vitems:
                    tmp, made = self._timeline_video(vitems, (w, h), (STATE.get("slows") or []) if use_fx else [],
                                                     end_at=duration)
                st = STATE.get("style", {})
                k = max(0.0, min(100.0, _num(st, "gint", 100))) / 100.0
                st = dict(st, **{n: _num(st, n, 0) * k for n in ("glow", "lneon", "ledge")})
                if not st.get("box") and kf_cues_have_glow(STATE.get("cues")):
                    st["_kfglow"] = 1       # a keyframed glow needs the glow pass / see-through letter layer too
                try:
                    fams = {str(st.get("font", "Arial"))} | {str((c.get("ov") or {}).get("font")) for c in STATE.get("cues", []) if (c.get("ov") or {}).get("font")}
                    gfs = [f for f in fams if f in GOOGLE_FONTS]
                    if with_lyrics and gfs:
                        ensure_google_fonts(gfs)
                        if FONT_FAILED:
                            prog_set(stage="Could not download font: " + ", ".join(FONT_FAILED) + " (check your internet) - using a default font")
                        FONTSDIR["dir"] = build_fontsdir([f for f in fams if f not in GOOGLE_FONTS])
                except Exception as e:
                    print("Could not prepare extra fonts:", e)
                ass = glow_ass = mask_ass = grade = None
                if with_lyrics:
                    if needs_letter_layer(st):
                        grade = letter_grade(st)
                        ass = build_ass(STATE["cues"], st, w, h, "main")
                        if _num(st, "glow", 0) > 0 or st.get("_kfglow"):
                            glow_ass = build_ass(STATE["cues"], st, w, h, "glow")
                        mask_ass = build_ass(STATE["cues"], st, w, h, "mask")
                    else:
                        ass = build_ass(STATE["cues"], st, w, h)
                suffix = "_lyrics" if with_lyrics else "_clean"
                requested_out = unquote(self.headers.get("X-Output-Name", "")).strip()
                if requested_out:
                    # Accept a filename only, not a directory supplied by the browser.
                    requested_out = requested_out.replace("\\", "/").split("/")[-1]
                    requested_out = re.sub(r"\.mp4$", "", requested_out, flags=re.I)
                    export_stem = re.sub(r'[<>:"/\\|?*\x00-\x1f]', "_", requested_out).strip(" .")[:120]
                    if not export_stem:
                        export_stem = f"{Path(name).stem}{suffix}"
                else:
                    export_stem = f"{Path(name).stem}{suffix}"
                if export_stem.upper() in {"CON", "PRN", "AUX", "NUL"} or re.match(r"^(COM|LPT)[1-9]$", export_stem, re.I):
                    export_stem = "_" + export_stem
                out = (_cache_dir("export-preview") / f"{uuid.uuid4().hex}.mp4"
                       if preview else OUT_DIR / f"{export_stem}.mp4")
                fps, has_audio = media_info(tmp)
                images, cuts = [], []
                if use_edits:
                    for im in STATE.get("images", []):
                        p = IMAGES.get(im.get("id"))
                        if p and os.path.exists(p):
                            images.append(dict(im, path=p))
                    cuts = list(STATE.get("cuts", []))
                end_at, full = _num(STATE, "endAt", 0), _num(STATE, "duration", 0)
                if 0 < end_at < full:
                    cuts.append({"a": end_at, "b": full})
                ms = STATE.get("music") or {}
                music = None
                if ms.get("mode", "off") != "off":
                    tracks = []
                    for t in ms.get("tracks", []):
                        m = MUSICS.get(t.get("id"))
                        if m and m.get("path") and os.path.exists(m["path"]):
                            tracks.append(dict(t, path=m["path"]))
                    if tracks:
                        music = dict(ms, tracks=tracks, path=tracks[0]["path"])
                src_fps = fps
                plat = PLATFORMS.get(self.headers.get("X-Platform", ""))
                fps_opt = self.headers.get("X-Fps", "style")
                st2 = dict(st)
                if use_fx:
                    if fps_opt in ("smooth60", "soft60"):
                        st2["fpsLook"] = fps_opt
                    elif fps_opt in ("90", "120", "144"):
                        st2["mbMode"], st2["hfrFps"] = "hfr", fps_opt
                    elif fps_opt == "src" and st2.get("mbMode") == "hfr":
                        st2["mbMode"] = "fast"
                    if plat and st2.get("mbMode") == "hfr" and _num(st2, "hfrFps", 144) > 60:
                        st2["hfrFps"] = "60"     # TikTok and Instagram accept 60 fps at most
                fx_list = video_filters(st2, h, src_fps, w) if use_fx else []
                if (use_fx and _num(st2, "mbAngle", 0) > 0
                        and not any(f.startswith("tmix=frames=") for f in fx_list)):
                    raise RuntimeError(
                        "Motion blur is enabled, but the export did not create its frame-blend filter. "
                        "Check the motion-blur settings and include video effects."
                    )
                out_fps = ((look_fps(st2, src_fps) or hfr_fps(st2, src_fps)) if use_fx else None) or src_fps
                if use_fx:     # the Adjust track (hidden adjustments are not sent by the page)
                    fx_list = fx_list + adjust_filters(STATE.get("adjusts"), h)
                if plat and float(out_fps) > 60.5:
                    fx_list = ["fps=60/1"] + fx_list
                    out_fps = Fraction(60)
                out_w, out_h = w, h
                notes = []
                if fx_list or ass or images or cuts:
                    ffm = find_ffmpeg()
                    if ffm:
                        fx_list = color_prefix(ffm, tmp, h) + fx_list
                if plat:
                    want_h = 0
                    short = min(w, h)
                    if short > 1080:        # both apps show 1080p at most: do not send more than that
                        k = 1080.0 / short
                        out_w, out_h = int(round(w * k / 2.0)) * 2, int(round(h * k / 2.0)) * 2
                        fx_list = fx_list + [f"scale={out_w}:{out_h}:flags=lanczos+accurate_rnd+full_chroma_int,setsar=1"]
                    if w > h:
                        notes.append("landscape picture: the apps will show black bars (they want 9:16)")
                    dur0 = duration
                    kp = _keep_segments(cuts, dur0) if cuts and dur0 > 0 else None
                    length = sum(b - a for a, b in kp) if kp else dur0
                    m = plat["mbps60"] if float(out_fps) > 30.5 else plat["mbps30"]
                    if plat["hard"]:
                        m = min(m, plat["hard"])
                    if plat["max_mb"] and length > 0:
                        fit = plat["max_mb"] * 8.0 * 0.92 / length - 0.13   # leave room for audio and the container
                        if fit < m:
                            m = max(1.5, fit)
                            notes.append("bitrate lowered to stay under the %d MB limit" % plat["max_mb"])
                    if plat["max_s"] and length > plat["max_s"] + 0.5:
                        notes.append("longer than %d s: Stories are 60 s each, so cut the video into parts before posting" % plat["max_s"])
                    EXPORT_OPT.update(mbps=m, cq=2, gop=max(1, int(round(float(out_fps) * 2))), abr="128k", ar=48000)
                elif want_h > h:      # upscale (Lanczos) before images and lyrics are drawn, so they stay sharp
                    out_h = want_h - want_h % 2
                    out_w = int(round(w * want_h / float(h) / 2.0)) * 2
                    fx_list = fx_list + [f"scale={out_w}:{out_h}:flags=lanczos+accurate_rnd+full_chroma_int,setsar=1"]
                used = burn_video(tmp, ass, out, fx_list,
                           images, cuts, duration, (out_w, out_h), out_fps, has_audio,
                           music=music, ass_glow=glow_ass, ass_mask=mask_ass,
                           encoder=encoder, quality=quality, grade=grade,
                           cinema=st2 if use_fx else None)
                if plat:
                    used += " | %s: %dx%d, %s fps, up to %.1f Mbps%s" % (
                        plat["name"], out_w, out_h, ("%.2f" % float(out_fps)).rstrip("0").rstrip("."),
                        EXPORT_OPT["mbps"], ("; " + "; ".join(notes)) if notes else "")
            finally:
                _fd = FONTSDIR.pop("dir", None)
                if _fd:
                    shutil.rmtree(_fd, ignore_errors=True)
                if not saved:
                    os.unlink(tmp)
                for _m in made or []:
                    try:
                        os.unlink(_m)
                    except OSError:
                        pass
                PROG.update(base=0.0, scale=1.0)
            if EXPORT_STOP.is_set():
                raise RuntimeError("Export cancelled.")
            PROG.update(frac=1.0, stage="Done", on=False)
            warn = ("Could not download the font " + ", ".join(FONT_FAILED)
                    + " (check your internet), so a default font was used for it.") if FONT_FAILED else ""
            complete = True
            self._send(200, json.dumps({"path": str(out), "encoder": used, "warning": warn}))
        except Exception as e:
            cancelled = EXPORT_STOP.is_set() or "cancel" in str(e).lower()
            PROG.update(frac=0.0 if cancelled else PROG.get("frac", 0.0),
                        stage="Cancelled" if cancelled else "Error", on=False)
            try:
                self._send(200 if cancelled else 500,
                           json.dumps({"error": "Export cancelled." if cancelled else str(e)}))
            except (BrokenPipeError, ConnectionResetError):
                pass
        finally:
            if preview and out and not complete:
                try:
                    out.unlink(missing_ok=True)
                except OSError:
                    pass
            _EXPORT_LOCK.release()


GFONT_LINK = "https://fonts.googleapis.com/css2?" + "&".join("family=" + f.replace(" ", "+") for f in GOOGLE_FONTS) + "&display=swap"
LOGO = 'data:image/png;base64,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'
APP_ICON_ICO = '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'

PAGE = r"""<!doctype html>
<html><head><meta charset="utf-8"><title>Sl-Envy __VERSION__</title>
<link rel="icon" type="image/png" href="__LOGO__">
<meta name="viewport" content="width=device-width,initial-scale=1">
<link rel="preconnect" href="https://fonts.googleapis.com"><link rel="preconnect" href="https://fonts.gstatic.com" crossorigin>
<link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Inter:wght@400;500;600;700&display=swap">
<link rel="stylesheet" href="__GFONTLINK__">
<style>/* ============================================================================
   LYRICS STUDIO — V8 "CONSOLE"
   A single, coherent design system. Replaces every earlier layered patch.
   Order: tokens → base → chrome → workspace → controls → panels → lyrics →
   preview → timeline → dialogs → library → animate → responsive.
   All IDs, classes and JS hooks are unchanged; this is a full visual rework.
   ============================================================================ */

/* ---------- 1. Tokens ---------- */
:root{
  color-scheme:dark;
  --bg:#08090c;
  --panel:#0f1116;
  --panel2:#13161c;
  --raised:#191d27;
  --field:#0a0b10;
  --line:#1e242e;
  --line2:#2a3342;
  --fg:#eef1f7;
  --mut:#8892a2;
  --mut2:#5a627036;
  --acc:#9188ff;
  --acc2:#b8b0ff;
  --accd:#6d64e8;
  --soft:rgba(145,136,255,.16);
  --soft2:rgba(145,136,255,.08);
  --err:#ff6b7a;
  --ok:#4ade80;
  --warn:#fbbf24;
  --ease:cubic-bezier(.22,.72,.24,1);
  --r-lg:14px; --r-md:10px; --r-sm:7px;
  --lw:292px;
  --rw:330px;
  --th:280px;
  --trk:64px;
  --t-video:#7b69f1;
  --t-music:#9d7cff;
  --t-text:#9b7cf6;
  --t-slow:#d4983e;
  --t-adj:#8876db;
  /* timeline track accent rgb values for rgba() usage */
  --t-video-rgb:123,105,241;
  --t-music-rgb:157,124,255;
  --t-text-rgb:155,124,246;
  --t-slow-rgb:212,152,62;
  --t-adj-rgb:136,118,219;
  --shadow-pop:0 20px 60px rgba(0,0,0,.55),0 4px 16px rgba(0,0,0,.35);
}

/* ---------- 2. Base ---------- */
*,*::before,*::after{box-sizing:border-box}
html,body{height:100%;overflow:hidden}
body{
  margin:0;display:flex;flex-direction:column;
  background:linear-gradient(180deg,#06070a 0%,#0a0c10 100%);
  color:var(--fg);
  font:13px/1.5 Inter,"Segoe UI",system-ui,sans-serif;
  -webkit-font-smoothing:antialiased;text-rendering:optimizeLegibility;
}
[hidden]{display:none!important}
::selection{background:var(--soft);color:#fff}
::placeholder{color:#5a6270}
:focus-visible{outline:2px solid rgba(145,136,255,.5);outline-offset:2px}
button,input,select,textarea,output{font-family:inherit}
output,.tick,input[type=number]{font-variant-numeric:tabular-nums}

/* scrollbars */
*{scrollbar-width:thin;scrollbar-color:#2a3342 transparent}
::-webkit-scrollbar{width:8px;height:8px}
::-webkit-scrollbar-track{background:transparent}
::-webkit-scrollbar-thumb{background:#2a3342;border-radius:99px}
::-webkit-scrollbar-thumb:hover{background:#3a4555}

/* Keep a subtle white outline at the edge of the content, not a dark cutoff. */
body::after{content:"";position:fixed;inset:0;border:1px solid rgba(241,237,255,.45);
 pointer-events:none;z-index:2147483602;box-sizing:border-box}
/* ---------- 3. Window chrome (frameless app window) ---------- */
.rz{position:fixed;z-index:2147483600;display:none;touch-action:none}
body.frameless .rz{display:block}
body.frameless.wmax .rz,body.frameless.fsmode .rz{display:none}
.rz.n{top:0;left:10px;right:10px;height:5px;cursor:ns-resize}
.rz.s{bottom:0;left:10px;right:10px;height:5px;cursor:ns-resize}
.rz.w{left:0;top:10px;bottom:10px;width:5px;cursor:ew-resize}
.rz.e{right:0;top:10px;bottom:10px;width:5px;cursor:ew-resize}
.rz.nw{top:0;left:0;width:10px;height:10px;cursor:nwse-resize}
.rz.se{bottom:0;right:0;width:10px;height:10px;cursor:nesw-resize}
.rz.ne{top:0;right:0;width:10px;height:10px;cursor:nesw-resize}
.rz.sw{bottom:0;left:0;width:10px;height:10px;cursor:nesw-resize}

/* ---------- 4. Top bar ---------- */
#topbar{
  flex:none;height:56px;display:flex;align-items:center;gap:12px;
  padding:0 18px;position:relative;z-index:60;
  background:linear-gradient(180deg,#0c0d12 0%,#090a0e 100%);
  border-bottom:1px solid var(--line);
}
#topbar::before{
  content:"";position:absolute;left:0;right:0;bottom:-1px;height:1px;
  background:linear-gradient(90deg,transparent 10%,rgba(145,136,255,.25) 50%,transparent 90%);
  pointer-events:none;
}
.brand{display:flex;align-items:center;gap:10px;font-size:15px;font-weight:700;letter-spacing:-.02em;color:#f4f6fa;white-space:nowrap}
#logo{width:28px;height:28px;object-fit:contain;border-radius:8px;background:linear-gradient(135deg,#1a1c2a,#252840);padding:3px;box-shadow:0 0 12px rgba(145,136,255,.3)}
.tbsep{width:1px;height:22px;background:var(--line2);flex:none}
.tbname{
  color:#b4bac8;font-size:12px;font-weight:500;
  max-width:min(28vw,460px);overflow:hidden;text-overflow:ellipsis;white-space:nowrap;
  padding:6px 14px;border:1px solid var(--line);border-radius:999px;
  background:var(--field);transition:border-color .15s;
}
.tbname:hover{border-color:var(--line2)}
.spacer{flex:1 1 auto;min-width:8px}
body.frameless #topbar .spacer{min-width:80px}
#autoNote{color:var(--mut);font-size:10.5px;margin:0 4px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
#goExport{
  flex:none;min-height:36px;padding:8px 20px;border-radius:var(--r-md);
  background:linear-gradient(135deg,var(--acc),#a088ff);border:1px solid transparent;color:#0c0a14;
  font-size:13px;font-weight:700;letter-spacing:.01em;
  box-shadow:0 6px 20px -4px rgba(145,136,255,.5);
  transition:all .15s;
}
#goExport:hover:not(:disabled){
  background:linear-gradient(135deg,var(--acc2),#b09aff);color:#0c0a14;
  transform:translateY(-2px);box-shadow:0 8px 26px -4px rgba(145,136,255,.6);
}
#wincap{display:none;align-items:center;gap:2px;margin-left:6px;flex:none}
body.frameless #wincap{display:inline-flex}
#wincap .wc{
  width:42px;height:30px;min-width:0;border-radius:6px;padding:0;
  background:transparent;border:0;box-shadow:none;color:#b9c0cc;font-size:14px;line-height:1;cursor:pointer;
}
#wincap .wc:hover:not(:disabled){background:rgba(255,255,255,.12);color:#fff;transform:none;filter:none;box-shadow:none}
#wincap .wc.wcx:hover:not(:disabled){background:#e5484d;color:#fff}
/* workspace options menu */
#workspaceMenu{position:relative;flex:none}
#workspaceMenu>summary{
  list-style:none;cursor:pointer;white-space:nowrap;user-select:none;
  min-height:29px;padding:5px 10px;font-size:11px;font-weight:600;
  color:#c8cfdb;background:var(--raised);border:1px solid var(--line);border-radius:var(--r-md);
}
#workspaceMenu>summary::-webkit-details-marker{display:none}
#workspaceMenu>summary::after{content:"⌄";margin-left:8px;color:var(--mut)}
#workspaceMenu[open]>summary{background:#20283a;border-color:#414d63;color:#fff}
.workspace-menu-pop{
  position:absolute;right:0;top:calc(100% + 8px);z-index:120;
  display:flex;flex-direction:column;gap:6px;width:236px;padding:11px;
  background:#161b25;border:1px solid var(--line2);border-radius:var(--r-lg);
  box-shadow:0 20px 50px rgba(0,0,0,.5);
}
.workspace-menu-pop .menu-heading{font-size:9px;font-weight:750;letter-spacing:.14em;text-transform:uppercase;color:var(--mut);margin-bottom:2px}
.workspace-menu-pop label.chk.amb{display:flex;align-items:center;gap:8px;padding:7px 9px;border:1px solid var(--line);border-radius:var(--r-md);background:var(--field);color:#ccd3de;font-size:11.5px;white-space:normal}
.workspace-menu-pop label.chk.amb:hover{border-color:var(--line2)}
.workspace-menu-pop label.chk.amb:has(input:checked){border-color:rgba(139,124,246,.45);background:var(--soft);color:#fff}
.workspace-menu-pop button{width:100%;text-align:left;min-height:29px}
.menu-divider{height:1px;background:var(--line);margin:3px 0}
/* panel show/hide buttons */
.pshow{min-height:29px;padding:5px 11px;font-size:11px}
.pshow.off{opacity:.5}

/* ---------- 5. Workspace grid & panes ---------- */
#workspace{
  flex:1 1 auto;min-height:0;display:grid;
  grid-template-columns:var(--lw) minmax(280px,1fr) var(--rw);
  grid-template-rows:minmax(0,1fr) var(--th);
  grid-template-areas:"l c r" "t t t";
  gap:10px;padding:10px;overflow:hidden;
}
.pane{
  position:relative;min-width:0;min-height:0;display:flex;flex-direction:column;
  overflow:hidden;background:var(--panel);
  border:1px solid var(--line);border-radius:var(--r-lg);
  box-shadow:0 2px 8px rgba(0,0,0,.25),inset 0 1px 0 rgba(255,255,255,.02);
}
#paneL{grid-area:l}
#paneR{grid-area:r}
#paneT{grid-area:t;background:var(--panel2)}
#paneC{grid-area:c;background:radial-gradient(ellipse at center,#0a0c12 0%,#060810 100%);border-color:#1a1e28;box-shadow:inset 0 0 80px rgba(0,0,0,.4)}
@media(min-width:1181px){
  body.hideL #paneL,body.hideR #paneR{display:none!important}
  body.hideL #workspace{grid-template-columns:0 minmax(280px,1fr) var(--rw)}
  body.hideR #workspace{grid-template-columns:var(--lw) minmax(280px,1fr) 0}
  body.hideL.hideR #workspace{grid-template-columns:0 minmax(280px,1fr) 0}
  body.hideL #workspace,body.hideR #workspace{column-gap:0}
}
/* panel resize grips */
.grip{position:absolute;z-index:25;background:transparent;transition:background .15s}
.grip:hover,.grip.drag{background:var(--acc)}
.grip.r{top:0;bottom:0;right:0;width:5px;cursor:ew-resize}
.grip.l{top:0;bottom:0;left:0;width:5px;cursor:ew-resize}
.grip.t{left:0;right:0;top:0;height:5px;cursor:ns-resize}

/* panel tabs */
.ptabsbar{
  flex:none;display:flex;align-items:center;gap:4px;
  padding:6px 8px 0;background:var(--panel2);
  border-bottom:1px solid var(--line);
}
.ptabsbar button{
  flex:1 1 0;min-width:0;min-height:33px;padding:6px 7px;
  background:transparent;border:0;border-radius:6px 6px 0 0;
  color:#8b95a6;font-size:11px;font-weight:650;letter-spacing:.02em;
  box-shadow:none;transform:none;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;
}
.ptabsbar button:hover:not(:disabled){transform:none;filter:none;box-shadow:none;background:rgba(255,255,255,.05);color:#e7ebf2}
.ptabsbar button.on{color:#eceaf8;background:#1d2331;box-shadow:inset 0 -2px var(--acc)}
.ptabsbar button.pclose{flex:0 0 28px;width:28px;min-width:28px;padding:0;border-radius:6px;color:#8b95a6;font-size:15px}
.ptabsbar button.pclose:hover:not(:disabled){background:rgba(229,72,77,.25);color:#fff;box-shadow:none}
#rtabs{overflow-x:auto;scrollbar-width:none}
#rtabs::-webkit-scrollbar{display:none}
#rtabs button{flex:0 0 auto}

.tabbody{
  flex:1 1 auto;min-height:0;overflow-y:auto;overflow-x:hidden;
  padding:16px;overscroll-behavior:contain;
  animation:fade .25s var(--ease);
}
.tabbody.flexcol{display:flex;flex-direction:column;gap:8px}
@keyframes fade{from{opacity:0;transform:translateY(-4px)}to{opacity:1;transform:none}}

/* ---------- 6. Sections & grids ---------- */
.sect{
  margin:0 0 12px;padding:0 1px 12px;
  border:0;border-bottom:1px solid #20272f;border-radius:0;background:transparent;
}
.sect:last-child{border-bottom:0;margin-bottom:0}
.sect h3{
  display:flex;align-items:center;gap:8px;margin:0 0 10px;
  font-size:9.5px;font-weight:750;letter-spacing:.14em;text-transform:uppercase;color:#a7b0c0;
}
.sect h3::before{content:"";width:3px;height:11px;border-radius:3px;background:var(--acc);flex:none}
.fgrid{display:grid;grid-template-columns:minmax(0,1fr) minmax(0,1fr);gap:9px 10px}
.fgrid select,.fgrid input[type=number],.fgrid input:not([type]),.fgrid input[type=text]{width:100%;min-width:0}
.fgrid .span2{grid-column:1/-1}
.btnrow{display:flex;flex-wrap:wrap;gap:7px;margin-top:9px;align-items:center}
.row{display:flex;gap:8px;flex-wrap:wrap;margin:7px 0 0;align-items:flex-end}
.row.tight{margin:0 0 6px;align-items:center}
.grid{display:grid;grid-template-columns:minmax(0,1.2fr) minmax(300px,1fr);gap:12px;align-items:start}
.xgrid{display:grid;grid-template-columns:minmax(0,1fr) minmax(0,1fr);gap:10px;align-items:end}
.xgrid>label{min-width:0}
.xgrid select,.xgrid input[type=text],.xgrid input{width:100%;min-width:0}

/* ---------- 7. Controls ---------- */
label{display:flex;flex-direction:column;gap:4px;min-width:0;color:#a9b2c1;font-size:11px;font-weight:500}
label.chk{flex-direction:row;align-items:center;gap:7px;color:#c9d0dc;font-size:11.5px;cursor:pointer}
label.chk input{flex:none}

select,input[type=text],input[type=number],textarea,input:not([type]){
  min-height:32px;padding:6px 11px;
  background:var(--field);color:#eef1f6;
  border:1px solid var(--line);border-radius:var(--r-md);
  font-size:12px;transition:border-color .15s,box-shadow .15s;
}
select:hover,input:hover,textarea:hover{border-color:var(--line2)}
select:focus,input:focus,textarea:focus{outline:none;border-color:var(--acc);box-shadow:0 0 0 3px var(--soft2)}
textarea{line-height:1.5;resize:vertical}
select{cursor:pointer}
option{background:#12161e;color:#eef1f6}

input[type=color]{width:100%;height:28px;padding:3px;background:var(--field);border:1px solid var(--line);border-radius:var(--r-md);cursor:pointer}

input[type=checkbox]{
  -webkit-appearance:none;appearance:none;width:15px;height:15px;margin:0;
  border:1px solid var(--line2);border-radius:4px;background:var(--field);
  display:inline-grid;place-content:center;cursor:pointer;
  transition:background .15s,border-color .15s;
}
input[type=checkbox]:hover{border-color:var(--acc)}
input[type=checkbox]:checked{background:var(--acc);border-color:var(--acc)}
input[type=checkbox]:checked::after{content:"";width:8px;height:4px;border-left:2px solid #fff;border-bottom:2px solid #fff;transform:translateY(-1px) rotate(-45deg)}

input[type=range]{
  -webkit-appearance:none;appearance:none;width:100%;height:18px;margin:0;
  background:transparent;border:0;padding:0;box-shadow:none;cursor:pointer;
}
input[type=range]::-webkit-slider-runnable-track{
  height:4px;border-radius:4px;
  background:linear-gradient(90deg,var(--acc) var(--p,50%),#313b4c var(--p,50%));
}
input[type=range]::-moz-range-track{height:4px;border-radius:4px;background:#313b4c}
input[type=range]::-moz-range-progress{height:4px;border-radius:4px;background:var(--acc)}
input[type=range]::-webkit-slider-thumb{
  -webkit-appearance:none;width:13px;height:13px;margin-top:-4.5px;border-radius:50%;
  background:#fff;border:3px solid var(--acc);box-shadow:0 1px 4px rgba(0,0,0,.5);
  transition:transform .12s;
}
input[type=range]::-moz-range-thumb{width:13px;height:13px;border-radius:50%;background:#fff;border:3px solid var(--acc);box-shadow:0 1px 4px rgba(0,0,0,.5)}
input[type=range]:hover::-webkit-slider-thumb{transform:scale(1.15)}
output{color:#e7ebf2;font-variant-numeric:tabular-nums}
output[contenteditable]{display:inline-block;min-width:2.2em;text-align:center;cursor:text;border-radius:5px;transition:background .15s,box-shadow .15s}
output[contenteditable]:hover{background:rgba(139,124,246,.18)}
output[contenteditable]:focus{background:var(--field);box-shadow:0 0 0 2px var(--acc);color:#fff}

button{
  min-height:32px;padding:6px 14px;
  background:var(--raised);color:#dde2ea;
  border:1px solid var(--line);border-radius:var(--r-md);
  font-size:12px;font-weight:600;letter-spacing:.01em;cursor:pointer;
  transition:background .15s,border-color .15s,color .15s,transform .12s,box-shadow .15s;
}
button:hover:not(:disabled){background:#252b3a;border-color:var(--line2);color:#fff;transform:translateY(-1px);box-shadow:0 2px 8px rgba(0,0,0,.2)}
button:active:not(:disabled){transform:translateY(0) scale(.98)}
button:disabled{opacity:.4;cursor:not-allowed}
button.sec{background:var(--panel2);color:#c8cfd8;border-color:var(--line)}
button.sec:hover:not(:disabled){background:#1e2430;border-color:var(--line2);color:#fff;box-shadow:0 2px 8px rgba(0,0,0,.2)}
button.tiny{min-height:26px;padding:4px 11px;font-size:11px;font-weight:600}
button.link{min-height:0;padding:0;border:0;background:none;color:var(--acc2);text-decoration:underline;text-underline-offset:2px;font-weight:550}
button.link:hover:not(:disabled){background:none;color:#c0b6ff;transform:none;box-shadow:none}
button.tiny{min-height:26px;padding:4px 10px;font-size:11px}

/* status & notes */
.note,#status{color:var(--mut);font-size:11px;line-height:1.55;margin-top:5px}
.note.err,#status.err,.err{color:var(--err)!important}
.busy::after{
  content:"";display:block;height:3px;margin-top:8px;border-radius:3px;
  background:linear-gradient(90deg,transparent,var(--acc),var(--acc2),transparent);
  background-size:220% 100%;animation:shimmer 1.1s linear infinite;
}
@keyframes shimmer{from{background-position:120% 0}to{background-position:-120% 0}}
.dis{opacity:.4}
kbd{
  background:var(--field);border:1px solid var(--line2);border-radius:5px;
  padding:1px 7px;font:11.5px ui-monospace,Consolas,monospace;box-shadow:0 1px 0 var(--line2);
}

/* collapsible option groups */
details.adv,details.lyrbox{
  border:1px solid var(--line);border-radius:var(--r-md);background:#10141c;
  padding:0 10px;
}
details.adv>summary,details.lyrbox>summary{
  cursor:pointer;list-style:none;user-select:none;
  display:flex;align-items:center;gap:8px;padding:8px 0;
  color:#a9b2c1;font-weight:600;font-size:11px;
}
details.adv>summary::-webkit-details-marker,details.lyrbox>summary::-webkit-details-marker{display:none}
details.adv>summary::before,details.lyrbox>summary::before{
  content:"";width:6px;height:6px;flex:none;
  border-right:2px solid var(--mut);border-bottom:2px solid var(--mut);
  transform:rotate(-45deg);transition:transform .2s;
}
details[open]>summary::before{transform:rotate(45deg)}
details[open]>summary{color:var(--fg)}
details.adv>.fgrid{padding-bottom:10px}
#onlineLyrics{border:1px solid var(--line);border-radius:var(--r-md);background:#10141c;padding:10px}

/* ---------- 8. Style tab (right panel) — REDESIGNED ---------- */
#rtab_style>.sect{
  padding:12px;margin-bottom:8px;border-radius:var(--r-lg);
  background:var(--panel2);border:1px solid var(--line);
}
#rtab_style>.sect h3{
  font-size:11px;font-weight:700;letter-spacing:.12em;text-transform:uppercase;
  color:var(--fg2);margin:0 0 10px;display:flex;align-items:center;gap:8px;
}
#rtab_style>.sect h3::before{
  content:'';width:3px;height:12px;border-radius:3px;background:var(--acc);flex:none;
}
#rtab_style .looks{display:grid;grid-template-columns:minmax(0,1fr) auto auto;gap:6px;align-items:end}
#rtab_style .looks label{min-width:0}
#rtab_style .looks select{width:100%;min-width:0}
#rtab_style .looks button{white-space:nowrap}
#rtab_style .pmenu{position:relative;margin:0 0 8px}
#pToggle{
  width:100%;text-align:left;display:flex;align-items:center;gap:6px;justify-content:space-between;
  padding:8px 12px;background:var(--field);border:1px solid var(--line);border-radius:var(--r-md);
  transition:border-color .15s,background .15s;
}
#pToggle:hover{border-color:var(--line2);background:var(--raised)}
#pToggle #pCur{margin-left:auto;opacity:.8;font-size:10.5px;font-weight:600;color:var(--acc2)}
.plist{
  position:absolute;left:0;right:0;top:calc(100% + 6px);z-index:40;
  display:flex;flex-direction:column;gap:3px;max-height:60vh;overflow:auto;
  padding:8px;background:var(--panel2);border:1px solid var(--line2);border-radius:var(--r-lg);
  box-shadow:0 16px 48px rgba(0,0,0,.6);
}
.plist[hidden]{display:none}
.plist .preset-heading{padding:10px 10px 4px;color:#a696cb;font-size:9px;line-height:1.2;font-weight:800;letter-spacing:.11em;text-transform:uppercase}
.plist button{
  width:100%;text-align:left;border-radius:var(--r-sm);padding:8px 12px;
  font-size:11.5px;min-height:32px;background:transparent;
  transition:background .15s,border-color .15s,color .15s;
}
.plist button:hover{background:rgba(255,255,255,.04)}
.plist button.cur{
  border-color:rgba(139,124,246,.6);background:var(--soft);color:#fff;
  box-shadow:inset 0 0 0 1px rgba(139,124,246,.4);
}
.pscope{display:flex;flex-wrap:wrap;gap:5px;align-items:center;margin:0 0 8px;font-size:10.5px;color:var(--mut)}
.pscope .pl{margin-right:2px}
.pscope label{
  display:inline-flex;flex-direction:row;align-items:center;gap:4px;
  padding:3px 9px;border:1px solid var(--line);border-radius:999px;background:var(--field);
  cursor:pointer;user-select:none;font-size:10.5px;transition:border-color .15s,background .15s,color .15s;
}
.pscope label:hover{border-color:var(--line2);color:var(--fg)}
.pscope label.on{border-color:rgba(139,124,246,.6);background:var(--soft);color:#fff}
.pscope input{display:none}
#ptabs{
  position:sticky;top:-13px;z-index:5;
  display:flex;flex-wrap:wrap;gap:5px;margin:0 -2px 12px;padding:6px 8px;
  background:var(--panel2);border:1px solid var(--line);border-radius:var(--r-md);
}
#ptabs button{
  min-height:30px;padding:5px 12px;background:var(--field);border:1px solid var(--line);
  border-radius:var(--r-sm);color:#8b95a6;font-size:10.5px;font-weight:650;
  transition:all .15s;
}
#ptabs button:hover:not(:disabled){
  background:var(--raised);border-color:var(--line2);color:#fff;transform:translateY(-1px);
}
#ptabs button.on{
  color:#fff;background:var(--soft);border-color:rgba(139,124,246,.5);
  box-shadow:inset 0 0 0 1px rgba(139,124,246,.3);
}
#ptabs .ind{display:none}
.pgroup{display:flex;flex-direction:column;gap:10px;min-width:0}
.psec{
  display:grid;grid-template-columns:minmax(0,1fr) minmax(0,1fr);
  gap:10px 12px;align-content:start;min-width:0;
  padding:14px;background:var(--panel2);
  border:1px solid var(--line);border-radius:var(--r-lg);margin-bottom:8px;
}
.psec>*{min-width:0;max-width:100%}
.psec .head{
  grid-column:1/-1;display:flex;align-items:center;gap:8px;margin:0 0 4px;padding:0;
  font-size:9.5px;font-weight:750;letter-spacing:.14em;text-transform:uppercase;color:#a7b0c0;
}
.psec .head::before{content:"";width:3px;height:11px;border-radius:3px;background:var(--acc);flex:none}
.psec>.pnote{grid-column:1/-1}
.psec label:not(.chk){display:flex;flex-direction:column;grid-column:1/-1;gap:5px;color:#a9b2c1;font-size:10.5px}
.psec label:not(.chk)>span:first-child{display:flex;align-items:baseline;justify-content:space-between;flex-wrap:wrap;gap:5px 10px;width:100%;color:#b7c0cf}
.psec label:not(.chk) select,.psec label:not(.chk) input{display:block;width:100%;min-width:0}
.psec label.chk{
  display:flex;flex-direction:row;align-items:center;gap:8px;
  padding:8px 11px;border:1px solid var(--line);border-radius:var(--r-sm);
  background:var(--field);color:#c9d0dc;font-size:11px;overflow-wrap:anywhere;
  cursor:pointer;transition:border-color .15s,background .15s;
}
.psec label.chk:hover{border-color:var(--line2);background:var(--raised)}
.psec output{
  min-width:30px;padding:1px 6px;text-align:center;
  background:var(--field);border:1px solid var(--line);border-radius:5px;
  color:#e4e1ff;font-size:10px;line-height:17px;
}
.psec select{width:100%}
.psec input[type=color]{height:27px}
.psec input[type=range]{margin-top:2px}
.pnote{
  grid-column:1/-1;color:var(--mut);font-size:10.5px;line-height:1.55;
  background:#10141c;border:1px solid var(--line);border-radius:6px;padding:6px 9px;
}

/* Export tab */
#rtab_export .sect{margin-bottom:10px;padding-bottom:11px}
#rtab_export .xgrid{grid-template-columns:minmax(0,1fr) minmax(0,1fr);gap:10px}
#rtab_export .xgrid>label:first-child:nth-last-child(odd){grid-column:1/-1}
#rtab_export .row{margin-top:4px}
#export:not(:disabled){flex:1;min-height:36px;background:var(--acc);border-color:var(--acc);color:#14111f;font-weight:700}
#export:not(:disabled):hover{background:var(--acc2);border-color:var(--acc2);color:#14111f}
#cancelExport{min-height:36px}
#eprog{margin-top:9px}
.pbar{height:9px;border-radius:99px;background:var(--field);border:1px solid var(--line);overflow:hidden}
#epfill{height:100%;width:100%;background:linear-gradient(90deg,#9f8cff,#8b5cf6,#d8b4fe);transition:width .3s}
/* export queue */
.qrow{display:flex;justify-content:space-between;align-items:center;gap:8px;padding:7px 2px;border-top:1px solid #20272f;font-size:11.5px}
.qrow .qn{flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.qrow .qs{color:var(--mut);flex:none}
.qrow.running .qs{color:#b3a7ff}
.qrow.done .qs{color:var(--ok)}
.qrow.error .qs{color:var(--err)}
.qrow button,.qrow a{font-size:10.5px;padding:2px 8px;min-height:22px;margin-left:6px}

/* pill choosers (e.g. lyric style in the Media tab) */
.pillfield{display:flex;flex-direction:column;gap:6px;font-size:11.5px;color:var(--mut)}
.presets{display:flex;flex-wrap:wrap;gap:5px;margin-bottom:8px}
.presets button{
  min-height:28px;padding:5px 13px;font-size:11px;border-radius:999px;
  background:var(--field);border:1px solid var(--line);
  transition:all .15s;
}
.presets button:hover{border-color:var(--line2);background:var(--raised);transform:translateY(-1px)}
.presets.pills{margin:0}
.presets.pills button.on{
  background:var(--soft);border-color:rgba(139,124,246,.6);color:var(--acc2);
  box-shadow:inset 0 0 0 1px rgba(139,124,246,.3);transform:none;
}

/* ---------- 9. Media tab ---------- */
#tab_media .sect:first-child .btnrow{display:grid;grid-template-columns:1fr 1fr;gap:7px}
#tab_media .sect:first-child .btnrow button{width:100%;min-height:31px}
#vidBtn{grid-column:1/-1;min-height:34px}
#musbox .fgrid{margin-top:8px}

/* ---------- 10. Lyrics tab ---------- */
.lytools{flex:none;display:flex;flex-direction:column;gap:7px}
.lytools .row{
  margin:0;padding:7px 9px;align-items:center;gap:6px;
  background:#141923;border:1px solid var(--line);border-radius:var(--r-md);
}
.lytools .row .gl{flex:1 0 100%;font-size:9px;font-weight:750;letter-spacing:.13em;text-transform:uppercase;color:#8b95a6;margin:0}
.lytools .row input{min-width:0}
.lytools .row input#find,.lytools .row input#repl{flex:1 1 40%!important}
#confbar{align-items:center;gap:8px;margin:0}
#selbar{display:flex;flex-wrap:wrap;gap:5px;align-items:center;margin:0;padding:7px 9px;background:rgba(139,124,246,.07);border:1px solid rgba(139,124,246,.3);border-radius:var(--r-md)}
#selbar[hidden]{display:none}
#selbar #selN{font-size:11px;color:#b9c1cf;margin-right:3px}
#selbar select{padding:2px 6px;font-size:11px;min-height:24px}
#tagSw,#tagChips{display:inline-flex;align-items:center;gap:4px;margin-left:5px}
#tagSw button,#tagChips button{width:16px;height:16px;min-width:0;min-height:16px;padding:0;border-radius:50%;border:2px solid rgba(255,255,255,.35);cursor:pointer;box-shadow:none}
#tagSw button:hover{border-color:#fff;transform:none}
#tagChips button{width:auto;height:18px;border-radius:9px;padding:0 8px;font-size:10px;font-weight:700;color:#111;border-color:transparent}
#cnote{margin:0}
#cues{
  flex:1 1 auto;min-height:120px;overflow:auto;
  border:1px solid var(--line);border-radius:var(--r-md);
  background:var(--field);padding:5px;
}
.cue{
  position:relative;display:grid;
  grid-template-columns:28px 1fr 1fr 30px 30px 30px;
  gap:6px;align-items:start;
  padding:6px 5px 6px 26px;border-radius:6px;
  border-bottom:1px solid #1c222c;
  outline:1px solid transparent;
  transition:background .15s,outline-color .15s;
}
.cue.hasl{grid-template-columns:28px 1fr 1fr minmax(70px,1.2fr) 30px 30px 30px}
.cue:hover{background:#171d28}
.cue.on{background:rgba(139,124,246,.1);outline-color:rgba(139,124,246,.35)}
.cue.sel{background:rgba(250,204,21,.09)!important;outline-color:rgba(250,204,21,.45)!important}
.cue .pick{position:absolute;left:6px;top:10px;width:14px;height:14px;margin:0;accent-color:var(--acc)}
.cue textarea{grid-row:2;grid-column:1/-1;width:100%;min-height:0;resize:vertical;field-sizing:content;font-family:inherit;font-size:12px}
.cue input{width:100%;min-width:0}
.cue .go,.cue .cut,.cue .del,.cue .sty{padding:3px 0;min-height:24px}
.cue .sty{font-size:11px}
.cue .sty.mod{border-color:rgba(217,70,239,.5);color:#f0c8fb}
.cue .sty.on{background:var(--soft);border-color:var(--acc)}
.cue select.lk{width:100%;padding:3px 5px;font-size:11.5px;min-height:24px}
/* per-line style editor (inline panel) */
.cstyle{grid-column:1/-1;border:1px solid var(--line);border-radius:var(--r-md);background:#121722;padding:9px;margin:2px 0 4px}
.cstyle .ct{font-size:10.5px;color:var(--mut);margin-bottom:6px}
.cgrid{display:grid;grid-template-columns:repeat(auto-fill,minmax(150px,1fr));gap:6px 10px}
.cstyle .crow{display:flex;gap:6px;flex-wrap:wrap;align-items:center;margin-top:8px}
/* confidence meter row */
.cb{
  grid-row:3;grid-column:1/-1;
  display:flex;flex-wrap:wrap;align-items:center;gap:8px;
  font-size:10.5px;color:var(--mut);padding:1px 2px;
}
.cmeter{display:inline-flex;gap:2px;flex:none}
.cmeter i{width:13px;height:5px;border-radius:2px;background:rgba(255,255,255,.12)}
.cb.high .cmeter i.on{background:#22c55e}
.cb.medium .cmeter i.on{background:#eab308}
.cb.low .cmeter i.on{background:#f87171}
.cb b{color:var(--fg);font-weight:650}
.cb.low b{color:#fecaca}
.cb button{padding:2px 8px;min-height:22px;font-size:10px}

/* ---------- 11. Preview (centre) ---------- */
#player{position:relative;flex:1 1 auto;min-height:0;display:flex;flex-direction:column;gap:8px;padding:14px 16px 10px}
#stagerow{flex:1 1 auto;min-height:0;display:flex;align-items:stretch;gap:7px;width:100%}
#stagewrap{
  flex:1 1 auto;min-width:0;min-height:0;
  display:flex;align-items:center;justify-content:center;overflow:hidden;
  background:radial-gradient(rgba(255,255,255,.045) 1px,transparent 1.2px) 0 0/22px 22px,#0a0d13;
  border:1px solid #232a36;border-radius:var(--r-lg);
}
.sbar{
  flex:none;width:24px;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:10px;
  color:#7d8798;font-size:9px;letter-spacing:.05em;text-transform:uppercase;user-select:none;
}
.sbar svg{opacity:.7}
.sbar input[type=range]{
  -webkit-appearance:none;appearance:none;
  writing-mode:vertical-lr;direction:rtl;
  width:6px;height:min(72%,260px);margin:0;padding:0;border:0;border-radius:99px;cursor:pointer;
  background:linear-gradient(to top,#b3a7ff var(--p,100%),rgba(255,255,255,.14) var(--p,100%));
}
.sbar input[type=range]::-webkit-slider-thumb{
  -webkit-appearance:none;width:14px;height:14px;margin:0;border-radius:50%;
  background:#fff;border:0;box-shadow:0 0 0 3px rgba(139,124,246,.3),0 2px 6px rgba(0,0,0,.6);
}
.sbar input[type=range]::-moz-range-thumb{width:14px;height:14px;border-radius:50%;background:#fff;border:0;box-shadow:0 0 0 3px rgba(139,124,246,.3),0 2px 6px rgba(0,0,0,.6)}
.sbar input[type=range]::-moz-range-track{background:transparent}

#stage{
  position:relative;background:#000;margin:0;overflow:hidden;
  border-radius:8px;border:1px solid #343d4d;
  box-shadow:0 0 0 1px rgba(0,0,0,.6),0 24px 60px -24px rgba(0,0,0,.8);
}
#stage .pv,#mb{filter:var(--vf,none);transform:var(--vt,scale(1)) var(--vsh,scale(1))}
.pv{position:absolute;left:0;top:0;width:100%;height:100%;display:none;background:#000;object-fit:contain}
#mb{position:absolute;inset:0;width:100%;height:100%;display:none;background:transparent;object-fit:contain;pointer-events:none}
#lybg{position:absolute;inset:0;width:100%;height:100%;display:none;pointer-events:none;background:transparent}
#lcv{position:absolute;inset:0;width:100%;height:100%;display:none;pointer-events:none}
#ov{position:absolute;inset:0;pointer-events:none}
#line,#lcv,#ov{text-rendering:geometricPrecision;-webkit-font-smoothing:antialiased;font-kerning:normal;font-feature-settings:"kern","liga"}
#lcv,#mb{image-rendering:auto}
#line span{white-space:pre-wrap}
#line{pointer-events:auto;cursor:grab;touch-action:none;user-select:none;border-radius:6px;outline:1px dashed transparent;outline-offset:6px;transition:outline-color .2s}
#line:hover{outline-color:rgba(255,255,255,.5)}
#line.drag{cursor:grabbing;outline-color:var(--acc)}
#imgs{position:absolute;inset:0;pointer-events:none;overflow:hidden}
#imgs img{position:absolute;user-select:none;-webkit-user-drag:none;cursor:move;pointer-events:auto;max-width:none}
/* video-fx overlay layers (JS toggles display + styles) */
#fadeov{position:absolute;inset:0;background:#000;opacity:0;pointer-events:none}
#fxvig,#fxgrain,#fxbar1,#fxbar2{position:absolute;pointer-events:none;display:none}
#fxvig,#fxgrain{inset:0}
#fxgrain{background-image:url("data:image/svg+xml;utf8,<svg xmlns='http://www.w3.org/2000/svg' width='220' height='220'><filter id='n'><feTurbulence type='fractalNoise' baseFrequency='.85' numOctaves='2' stitchTiles='stitch'/></filter><rect width='100%25' height='100%25' filter='url(%23n)'/></svg>");mix-blend-mode:overlay}
#fxbar1,#fxbar2{left:0;right:0;background:#000}
#fxbar1{top:0}
#fxbar2{bottom:0}
/* empty state */
#empty{
  position:absolute;inset:0;z-index:2;
  display:flex;flex-direction:column;align-items:center;justify-content:center;gap:12px;
  padding:20px;text-align:center;line-height:1.6;
  color:#a6afc0;font-size:12.5px;pointer-events:none;
  background:rgba(9,12,18,.96);
}
#empty button{pointer-events:auto}
#empty>div:first-child{color:#dfe4ec;font-size:14px;font-weight:650;letter-spacing:-.01em}
#emptyRow{display:flex;gap:8px;align-items:center;justify-content:center;flex-wrap:wrap}
#emptyRow button{min-height:31px}
#emptyBtn{background:var(--acc);border-color:var(--acc);color:#14111f;font-weight:650}
#emptyBtn:hover:not(:disabled){background:var(--acc2);border-color:var(--acc2);color:#14111f}
#stage:has(#empty:not([hidden])) #ov,
#stage:has(#empty:not([hidden])) #lcv{opacity:0!important;visibility:hidden!important}

/* transport bar */
#ctrl{
  flex:none;display:flex;align-items:center;gap:9px;
  padding:7px 10px;background:#12161f;
  border:1px solid var(--line);border-radius:var(--r-md);
}
#ctrl button{min-width:0;white-space:nowrap;min-height:28px}
#ctrl #play{min-width:66px;background:var(--acc);border-color:var(--acc);color:#14111f;font-weight:650}
#ctrl #play:hover:not(:disabled){background:var(--acc2);border-color:var(--acc2);color:#14111f}
#ctrl #seek{flex:1 1 auto;width:auto;min-width:60px}
#ctrl #time{flex:none;min-width:84px;text-align:center;white-space:nowrap;color:#a9b2c1;font-size:11px}
#ctrl #posInfo{width:28px;min-width:28px;padding:0;font-weight:700}
#ctrl #pscale{flex:none;width:80px}
#posnote{
  position:absolute;left:50%;bottom:46px;transform:translateX(-50%);
  display:none;width:min(560px,92%);z-index:60;margin:0;padding:11px 14px;text-align:left;
  background:#141a26;border:1px solid rgba(139,124,246,.4);border-radius:var(--r-md);
  box-shadow:0 16px 44px rgba(0,0,0,.55);
  font-size:11.5px;line-height:1.55;color:#c2c8d6;
}
#posnote.open{display:block}
#posnote #posTxt{display:inline}
#posnote button.link{font-size:11px;color:#ada5ff}

/* fullscreen & pseudo-fullscreen */
#player:fullscreen,#player.fakefs{background:#000;display:flex;flex-direction:column;padding:0;color:#fff}
#player:fullscreen #stagewrap,#player.fakefs #stagewrap{position:absolute;inset:0;min-height:0;display:flex;align-items:center;justify-content:center;background:none;border:0}
#player:fullscreen #stage,#player.fakefs #stage{margin:0;border-radius:0;border:0;box-shadow:none}
#player:fullscreen #ctrl,#player.fakefs #ctrl{position:absolute;left:12px;right:12px;bottom:12px;z-index:20;margin:0;background:rgba(0,0,0,.62);backdrop-filter:blur(8px)}
#player:fullscreen .sbar,#player.fakefs .sbar{display:none}
#player.fakefs{position:fixed;inset:0;z-index:2147483000;margin:0;width:auto;height:auto;max-width:none;border-radius:0}

/* ---------- 12. Timeline — overhauled ---------- */
/* Toolbar */
#tlbar{
  flex:none;display:flex;flex-wrap:wrap;align-items:center;
  gap:6px 10px;max-height:100px;overflow-y:auto;
  padding:8px 14px;
  background:var(--panel2);
  border-bottom:1px solid var(--line);scrollbar-width:thin;
}
#tlbar .grp{
  display:flex;flex-wrap:nowrap;align-items:center;gap:5px;
  padding:0;white-space:nowrap;
  background:transparent;border:0;
}
#tlbar .gl{font-size:8px;font-weight:750;letter-spacing:.13em;text-transform:uppercase;color:#6e758a;margin-right:4px;flex:none}
#tlbar button.tiny{min-height:28px;padding:5px 12px;font-size:11px;font-weight:600}
#tlbar label{flex-direction:row;align-items:center;gap:5px;flex:none;color:#9ba4b4;font-size:10.5px;white-space:nowrap}
#tlbar input[type=number]{width:54px;min-height:28px;padding:4px 6px;font-size:11px}
#tlbar select{min-height:28px;padding:3px 7px;font-size:11px;max-width:120px}
#tlbar #slSpeed{width:90px}
#tlbar #slMode{width:106px}
#tlbar #tlz{width:80px;flex:none}
#tlbar .note{margin:0;font-size:10px}
#tlnote{flex:none;margin:0!important;padding:5px 12px 2px;color:#666e7f;font-size:10px;line-height:1.4}
/* track chips in trkbar */
#trkbar{display:flex;flex-wrap:wrap;gap:6px;padding:6px 14px 5px;background:var(--panel2);border-bottom:1px solid var(--line)}
#trkbar[hidden],#adjbar[hidden],#tlLegend[hidden]{display:none}
#tlLegend{display:flex;flex-wrap:wrap;gap:6px;align-items:center;padding:3px 14px 5px;font-size:10.5px;color:var(--mut);background:var(--panel2);border-bottom:1px solid var(--line)}
#tlLegend .chip{padding:2px 9px;border:1px solid;border-radius:10px;color:#fff;max-width:240px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-size:10px}
/* track chips */
.tkc{
  display:flex;align-items:center;gap:5px;
  padding:4px 6px 4px 10px;font-size:10.5px;
  border:1px solid var(--line);border-radius:var(--r-md);background:var(--field);color:#b0b9c8;
  transition:border-color .15s,background .15s;
}
.tkc:hover{border-color:var(--line2);background:var(--raised)}
.tkc .tn{font-weight:650;margin-right:2px;letter-spacing:.01em}
.tkc button{
  min-width:0;width:24px;height:24px;min-height:24px;padding:0;
  font-size:11.5px;line-height:1;
  background:var(--raised);border:1px solid var(--line);border-radius:6px;
  color:#8a95a6;
  transition:background .15s,border-color .15s,color .15s,transform .12s;
  box-shadow:none;
}
.tkc button:hover:not(:disabled){
  background:var(--panel);border-color:var(--line2);color:#d8dfe8;
  transform:translateY(-1px);
}
.tkc button.on{
  background:var(--soft);border-color:rgba(145,136,255,.35);color:#d5cfff;
}
.tkc button:disabled{opacity:.3}
.tkc.off .tn{opacity:.45;text-decoration:line-through}
.trk.off .lane,.trk.off .tlname{opacity:.3}
.trk.off .bar,.trk.off .vbar{filter:grayscale(1) brightness(.6)}
.trk.locked .bar,.trk.locked .vbar,.trk.locked .vvoid{cursor:not-allowed}
.trk.locked .lane{background-image:repeating-linear-gradient(135deg,rgba(255,255,255,.04) 0 6px,transparent 6px 12px)}
body.tk-hide-video #stage .pv,body.tk-hide-video #stage #mb{visibility:hidden}
body.tk-hide-text #ov,body.tk-hide-text #lcv{display:none!important}
/* adjust bar */
#adjbar{display:flex;flex-wrap:nowrap;gap:4px 10px;align-items:center;padding:4px 14px;font-size:10.5px;overflow-x:auto;white-space:nowrap;background:#0d1016;border-bottom:1px solid #1e222b}
#adjbar label{display:flex;flex-direction:row;align-items:center;gap:4px;flex:none}
#adjbar input[type=range]{width:74px}
#adjbar input[type=number]{width:54px;padding:1px 4px;min-height:24px}
#adjbar button{flex:none;padding:1px 8px;min-height:22px}
#adjbar output{min-width:26px;color:var(--mut)}

/* ---------- Timeline scroll & canvas ---------- */
#tlscroll{flex:1 1 auto;min-height:0;overflow:auto;padding:10px 14px 14px;background:var(--bg)}
#tlscroll.libdrop{outline:2px dashed var(--acc);outline-offset:-4px}
#tl{
  position:relative;width:calc(var(--tlz,1)*100%);min-width:100%;
  background:var(--panel);border:1px solid var(--line);border-radius:var(--r-lg);
  padding:6px 8px 8px;user-select:none;touch-action:none;overflow:hidden;
}

/* Ruler row */
.tlrow{display:flex;align-items:stretch;gap:0;margin:0;min-height:38px;border-bottom:1px solid var(--line)}
.tlrow:last-child{border-bottom:0}

/* Track label pill — sticky on left, colored accent per track */
.tlname{
  position:sticky;left:8px;z-index:6;width:72px;flex:none;
  display:flex;align-items:center;justify-content:center;
  font-size:9px;font-weight:700;letter-spacing:.06em;text-transform:uppercase;color:#7a8596;
  overflow:hidden;text-overflow:ellipsis;white-space:nowrap;cursor:pointer;
  background:var(--panel2);border-radius:var(--r-md);padding:5px 8px;margin:5px 0;
  border:1px solid var(--line);
  transition:background .15s,color .15s,border-color .15s;
}
.tlname:hover{background:var(--raised);color:#a8b4c4;border-color:var(--line2)}
.trk[data-trk=video] .tlname{background:rgba(var(--t-video-rgb),.08);border-color:rgba(var(--t-video-rgb),.25);color:#8bb0d8}
.trk[data-trk=audio] .tlname{background:rgba(var(--t-music-rgb),.08);border-color:rgba(var(--t-music-rgb),.25);color:#6fc4d6}
.trk[data-trk=text] .tlname{background:rgba(var(--t-text-rgb),.08);border-color:rgba(var(--t-text-rgb),.25);color:#b0a4f4}
.trk[data-trk=image] .tlname{background:rgba(192,132,252,.08);border-color:rgba(192,132,252,.25);color:#d4b0ff}
.trk[data-trk=adjust] .tlname{background:rgba(var(--t-adj-rgb),.08);border-color:rgba(var(--t-adj-rgb),.25);color:#8fb0d4}
#rowSlow .tlname{background:rgba(var(--t-slow-rgb),.08);border-color:rgba(var(--t-slow-rgb),.25);color:#daa86a}

/* Lane canvas */
.lane{
  position:relative;flex:1;min-width:0;height:var(--trk);
  background:var(--field);border-radius:var(--r-md);overflow:hidden;cursor:pointer;
  margin:4px 0 4px 10px;
  border:1px solid rgba(255,255,255,.02);
  box-shadow:inset 0 1px 2px rgba(0,0,0,.2);
}
/* Per-track lane tint */
.trk[data-trk=video] .lane{background:linear-gradient(180deg,rgba(var(--t-video-rgb),.05) 0%,rgba(var(--t-video-rgb),.015) 100%)}
.trk[data-trk=audio] .lane{background:linear-gradient(180deg,rgba(var(--t-music-rgb),.05) 0%,rgba(var(--t-music-rgb),.015) 100%)}
.trk[data-trk=text] .lane{background:linear-gradient(180deg,rgba(var(--t-text-rgb),.06) 0%,rgba(var(--t-text-rgb),.02) 100%)}
#laneR{height:22px;cursor:pointer;background:rgba(255,255,255,.015);box-shadow:none;border-radius:0;margin:0;border:0;border-bottom:1px solid var(--line)}
#laneL{height:46px}
#laneAdj{height:34px}
#rowSlow[style*="display:none"],#rowAdj[style*="display:none"]{margin:0}

/* Ruler ticks */
.tick{position:absolute;top:0;bottom:0;border-left:1px solid var(--line2);padding:4px 0 0 6px;font-size:9px;font-weight:600;color:#6a7482;white-space:nowrap;pointer-events:none;letter-spacing:.02em}

/* Playhead — bright accent line + triangle head */
#ph{
  position:absolute;top:0;bottom:0;width:2px;margin-left:-1px;
  background:var(--acc);
  box-shadow:0 0 8px rgba(145,136,255,.6);
  pointer-events:none;z-index:7;display:none;
}
#ph::before{
  content:"";position:absolute;top:2px;left:50%;transform:translateX(-50%);
  width:0;height:0;
  border-left:5px solid transparent;
  border-right:5px solid transparent;
  border-top:6px solid var(--acc);
  filter:drop-shadow(0 0 3px rgba(145,136,255,.8));
}

/* ---------- Video clip areas ---------- */
.clip{
  position:absolute;top:0;bottom:0;box-sizing:border-box;
  background:rgba(var(--vc,78,123,189),.22);
  border-right:1px solid rgba(0,0,0,.4);border-radius:0;
  font-size:10.5px;color:#ccd6e8;padding:5px 8px;
  overflow:hidden;white-space:nowrap;pointer-events:none;text-shadow:0 1px 3px rgba(0,0,0,.7);
  transition:box-shadow .18s;
}
.clip.cur{box-shadow:inset 0 0 0 2px rgba(145,136,255,.7)}
.clip.del{background:repeating-linear-gradient(45deg,rgba(110,46,54,.45),rgba(110,46,54,.45) 6px,rgba(68,30,36,.45) 6px,rgba(68,30,36,.45) 12px);color:#e5b3b8}

/* Draggable video bars */
.vbar{
  position:absolute;top:4px;bottom:4px;box-sizing:border-box;
  border-radius:var(--r-md);cursor:grab;overflow:hidden;white-space:nowrap;
  font-size:10.5px;color:#e4eef8;padding:5px 12px;
  background:rgba(var(--vc,78,123,189),.4);
  border:1px solid rgba(var(--vc,78,123,189),.7);
  box-shadow:0 1px 3px rgba(0,0,0,.25),inset 0 1px 0 rgba(255,255,255,.1);
  text-shadow:0 1px 2px rgba(0,0,0,.5);touch-action:none;
  transition:background .15s,border-color .15s;
}
.vbar:hover{background:rgba(var(--vc,78,123,189),.5);border-color:rgba(var(--vc,78,123,189),.85)}
.vbar:active{cursor:grabbing}
.vbar .vt{position:relative;z-index:1;pointer-events:none;font-weight:600}
.vbar .h{position:absolute;top:0;bottom:0;width:10px;background:rgba(255,255,255,.2);cursor:ew-resize;z-index:2;border-radius:4px}
.vbar .h.l{left:0}.vbar .h.r{right:0}
.vbar .h:hover{background:rgba(255,255,255,.5)}
.vbar .wave{fill:rgba(255,255,255,.4)}
.vbar.del{background:repeating-linear-gradient(45deg,rgba(110,46,54,.4),rgba(110,46,54,.4) 6px,rgba(68,30,36,.4) 6px,rgba(68,30,36,.4) 12px);border-color:#944858;color:#eebfc5}
.vbar.sel{outline:2px solid var(--acc2);outline-offset:-2px;box-shadow:0 0 0 3px rgba(145,136,255,.2)}
.vbar.cur{box-shadow:inset 0 0 0 2px var(--acc)}
.vbar.snap{box-shadow:0 0 0 2px var(--acc2),0 0 10px rgba(145,136,255,.5)}
.vvoid{
  position:absolute;top:3px;bottom:3px;box-sizing:border-box;
  border:1px dashed #3a4360;border-radius:7px;
  background:repeating-linear-gradient(45deg,rgba(255,255,255,.025),rgba(255,255,255,.025) 6px,transparent 6px,transparent 12px);
  display:flex;align-items:center;justify-content:center;
  font-size:10px;color:#6a7590;overflow:hidden;white-space:nowrap;cursor:pointer;
  transition:border-color .15s,color .15s,background .15s;
}
.vvoid:hover{border-color:#9b9db8;color:#d8dbe8;background:rgba(255,255,255,.07)}
.vpad{position:absolute;top:0;bottom:0;background:repeating-linear-gradient(135deg,rgba(0,0,0,.3),rgba(0,0,0,.3) 5px,transparent 5px,transparent 10px);pointer-events:auto}

/* ---------- Generic bars (music / lyrics / slow / adjust) ---------- */
.bar{
  position:absolute;top:4px;bottom:4px;box-sizing:border-box;
  border-radius:var(--r-md);cursor:grab;font-size:10.5px;color:#efeaff;
  padding:5px 10px;overflow:hidden;white-space:nowrap;
  text-shadow:0 1px 2px rgba(0,0,0,.5);
  box-shadow:0 1px 3px rgba(0,0,0,.25),inset 0 1px 0 rgba(255,255,255,.08);
  transition:background .15s,border-color .15s;
}
.bar .h{position:absolute;top:0;bottom:0;width:8px;cursor:ew-resize;background:rgba(255,255,255,.2);z-index:2;border-radius:4px}
.bar .h.l{left:0}.bar .h.r{right:0}
.bar .h:hover{background:rgba(255,255,255,.5)}
.bar.sel{outline:2px solid var(--acc2);outline-offset:-2px;box-shadow:0 0 0 3px rgba(145,136,255,.2)}
.bar.snap{box-shadow:0 0 0 2px var(--acc2),0 0 10px rgba(145,136,255,.5)}

/* Music bars */
.bar.mus{
  background:rgba(43,168,192,.4);
  border:1px solid rgba(60,195,220,.65);color:#daf7ff;
}
.bar.mus:hover{background:rgba(43,168,192,.5);border-color:rgba(60,195,220,.8)}
.bar.mus .h{background:rgba(102,210,228,.5)}
.bar.mus .h:hover{background:rgba(102,210,228,.75)}
.bar.mus.sel{outline-color:#c4b5fd}
.bar.mus>span:not(.h){position:relative;z-index:1;font-weight:600}

/* Lyric line bars */
.bar.ln{
  top:5px;bottom:5px;padding:3px 8px;font-size:10px;line-height:17px;font-weight:650;border-radius:var(--r-sm);
  background:rgba(var(--t-text-rgb),.35);
  border:1px solid rgba(var(--t-text-rgb),.6);color:#e6e1ff;
}
.bar.ln .h{width:6px}
.bar.ln:hover{background:rgba(var(--t-text-rgb),.45);border-color:rgba(var(--t-text-rgb),.75)}
.bar.ln.on{
  background:rgba(var(--t-text-rgb),.65);
  border-color:var(--acc2);box-shadow:0 0 0 1px rgba(184,176,255,.4);
}
.bar.ln.sel{outline-color:#facc15}
.bar.ln.cf-medium{box-shadow:inset 0 -2px 0 var(--warn)}
.bar.ln.cf-low{box-shadow:inset 0 -2px 0 var(--err)}
.bar.ln.on.cf-medium{box-shadow:0 0 0 1px rgba(184,176,255,.4),inset 0 -2px 0 var(--warn)}
.bar.ln.on.cf-low{box-shadow:0 0 0 1px rgba(184,176,255,.4),inset 0 -2px 0 var(--err)}

/* Slow-motion bars */
.bar.slow{
  background:rgba(var(--t-slow-rgb),.4);
  border:1px solid rgba(var(--t-slow-rgb),.65);color:#ffefd8;font-weight:650;
}
.bar.slow:hover{background:rgba(var(--t-slow-rgb),.5);border-color:rgba(var(--t-slow-rgb),.8)}
.bar.slow .h{background:rgba(230,178,94,.5);width:8px}
.bar.slow .h:hover{background:rgba(230,178,94,.75)}
.bar.slow.sel{outline-color:#fde68a}
#laneS{background:linear-gradient(180deg,rgba(var(--t-slow-rgb),.04) 0%,transparent 100%)}

/* Adjustment bars */
.bar.adj{
  background:rgba(var(--t-adj-rgb),.3);
  border:1px solid rgba(var(--t-adj-rgb),.55);color:#e2eaf5;
}
.bar.adj:hover{background:rgba(var(--t-adj-rgb),.4);border-color:rgba(var(--t-adj-rgb),.7)}
.bar.adj.sel{outline-color:#c0d5ea}
.bar.adj .h{background:rgba(var(--t-adj-rgb),.55)}

/* Waveforms */
.wave{position:absolute;left:0;top:0;width:100%;height:100%;pointer-events:none;overflow:hidden}
.wave.video{fill:rgba(200,218,238,.48)}
.wave.music{fill:rgba(170,230,240,.65)}

/* Fade handles */
.fd{position:absolute;top:22px;bottom:0;pointer-events:none;z-index:1}
.fd.i{left:0}.fd.o{right:0}
.fd svg{width:100%;height:100%;display:block}
.fh{
  position:absolute;top:calc(50% + 11px);width:18px;height:18px;border-radius:50%;box-sizing:border-box;
  background:#e8e4ff;border:2px solid #12161e;
  box-shadow:0 0 0 1px rgba(145,136,255,.6),0 2px 6px rgba(0,0,0,.55);
  cursor:ew-resize;z-index:5;opacity:0;transition:opacity .15s,scale .12s;touch-action:none;
}
.vbar:hover .fh,.bar:hover .fh,.fh.set{opacity:1}
.fh:hover{scale:1.15;background:#ded8ff}
.fh.set{background:#b3a7ff}

/* Split handle between joined clips */
.split{
  position:absolute;top:0;bottom:0;width:14px;margin-left:-7px;cursor:ew-resize;z-index:2;
  background:linear-gradient(90deg,transparent 6px,var(--acc) 6px,var(--acc) 8px,transparent 8px);
  opacity:.7;transition:opacity .15s;
}
.split:hover{opacity:1}

/* Context menus */
#mmenu,#smenu{
  position:fixed;z-index:95;min-width:214px;padding:5px;
  background:#181c27;border:1px solid #2e3344;border-radius:var(--r-md);
  box-shadow:0 18px 44px rgba(0,0,0,.58);
}
#mmenu[hidden],#smenu[hidden]{display:none}
#mmenu button,#smenu button{display:block;width:100%;text-align:left;background:transparent;border:0;box-shadow:none;border-radius:5px;padding:7px 11px;font-size:11.5px;color:#d4dae8;transition:background .12s,color .12s}
#mmenu button:hover:not(:disabled),#smenu button:hover:not(:disabled){background:var(--soft);transform:none;box-shadow:none;filter:none;color:#fff}

/* ---------- 13. Dialogs, popovers, status ---------- */
#qedit{
  position:fixed;top:62px;right:calc(var(--rw) + 20px);z-index:85;
  width:min(470px,calc(100vw - 32px));max-height:calc(100vh - 120px);overflow:auto;
  background:#141923;border:1px solid rgba(139,124,246,.4);border-radius:var(--r-lg);
  padding:11px 12px 13px;box-shadow:0 24px 70px rgba(0,0,0,.55);
  animation:fade .25s var(--ease);
}
#qedit[hidden]{display:none}
#qedit .qh{display:flex;align-items:center;gap:6px;margin-bottom:9px;font-weight:650;font-size:12px}
#qedit .qh .t{flex:1;color:#cdd4e0}
#qedit textarea{width:100%;resize:vertical;margin-bottom:7px;font-family:inherit}
#qedit .cstyle{margin:0;border:0;background:none;padding:0}
#qedit .cstyle .ct{display:none}
#kbmodal{position:fixed;inset:0;z-index:120;display:flex;align-items:center;justify-content:center;background:rgba(4,6,10,.68);backdrop-filter:blur(4px)}
#kbmodal .box{background:#161b25;border:1px solid var(--line2);border-radius:12px;padding:16px 20px;min-width:300px;box-shadow:0 30px 80px rgba(0,0,0,.6)}
#kbmodal h3{margin:0 0 8px;font-size:13px}
#kbmodal table{border-collapse:collapse;width:100%}
#kbmodal td{padding:4px 8px;font-size:11.5px;color:#c9d0dc}
/* projects dialog */
.pjmask{position:fixed;inset:0;z-index:2147483200;display:flex;align-items:center;justify-content:center;background:rgba(4,5,9,.66);backdrop-filter:blur(4px)}
.pjmask[hidden]{display:none}
.pjbox{
  width:min(580px,92vw);max-height:84vh;overflow:auto;
  background:#141923;border:1px solid var(--line2);border-radius:12px;
  padding:16px;box-shadow:0 30px 80px rgba(0,0,0,.6);color:var(--fg);
}
.pjhead{display:flex;align-items:center;justify-content:space-between;margin-bottom:10px;font-size:14px}
.pjsave{display:flex;gap:8px;margin-bottom:8px}
.pjsave input{flex:1;min-width:0}
.pjrec{border:1px solid rgba(139,124,246,.5);border-radius:var(--r-md);padding:10px;margin-bottom:10px;background:var(--soft)}
.pjrec .row{margin-top:8px}
.pjrow{display:flex;gap:8px;align-items:center;padding:8px 0;border-top:1px solid #20272f}
.pjn{flex:1;min-width:0;display:flex;flex-direction:column}
.pjn span{opacity:.6;font-size:10.5px}
.pjfoot{display:flex;gap:8px;align-items:center;margin-top:10px;flex-wrap:wrap}
/* Project library: creation, renaming and drag-to-new-project. */
.pjnewbar{display:flex;gap:7px;flex-wrap:wrap;margin:10px 0 8px}
.pjnewbar button{flex:1;min-width:155px;min-height:33px}
.pjdrop{border:1px dashed #594979;border-radius:10px;padding:13px;text-align:center;
 background:#131117;color:#cfc5e8;font-size:11px;line-height:1.6;cursor:pointer;transition:background .18s,border-color .18s}
.pjdrop small{display:block;color:#9793a1;font-size:10px}
.pjdrop:hover,.pjdrop.pjdrop-active{border-color:#a58cf5;background:rgba(137,112,218,.13)}
.pjsectionlabel{font-size:10px;font-weight:750;letter-spacing:.06em;color:#a8a2b2;
 text-transform:uppercase;margin:13px 0 4px;display:flex;justify-content:space-between}
.pjrow.current{background:rgba(140,108,221,.08);border-radius:8px;padding-left:8px;padding-right:6px}
.pjrow .pjactions{display:flex;flex-wrap:wrap;gap:5px}
.pjrow .pjactions button{font-size:10px;padding:5px 8px}
.pjrow .pjcurrent{font-size:10px;color:#c8b2ff;font-weight:650;margin-top:2px}
@media(max-width:560px){.pjrow{align-items:flex-start;flex-direction:column}.pjrow .pjactions{width:100%}.pjrow .pjactions button{flex:1}}
/* songs found online / extra songs */
#songExtra{display:flex;flex-direction:column;gap:6px;margin-top:4px}
#songExtra>div{display:flex;gap:6px;align-items:flex-end;padding:7px 9px;border:1px solid var(--line);border-radius:var(--r-md);background:#10141c}
#songExtra .xs-title,#songExtra .xs-artist{min-width:0}
#songExtra button{min-height:24px;padding:2px 8px}
/* toast & idle warnings */
#toast{
  position:fixed;left:50%;bottom:22px;transform:translateX(-50%);z-index:9998;
  padding:8px 16px;border-radius:999px;pointer-events:none;
  background:#1a2130;border:1px solid rgba(139,124,246,.55);color:#e6e9f4;font-size:12px;
  box-shadow:0 10px 32px rgba(0,0,0,.4);
}
#idlebar{
  position:fixed;left:50%;top:10px;transform:translateX(-50%);z-index:9999;
  max-width:min(92vw,620px);padding:10px 16px;border-radius:10px;text-align:center;
  background:#3b2a05;border:1px solid #facc15;color:#fff3c4;font-size:12.5px;
  box-shadow:0 8px 30px rgba(0,0,0,.5);
}
#idlebar.stopped{background:#3b0d12;border-color:#f87171;color:#ffd9dc}

/* ---------- 14. Library drawer (Medal clips) ---------- */
#libDrawer{
  position:fixed;left:12px;top:60px;z-index:85;
  width:min(380px,calc(100vw - 24px));max-height:calc(100vh - 84px);overflow:auto;
  display:flex;flex-direction:column;gap:8px;padding:10px;
  background:#12161f;border:1px solid var(--line2);border-radius:12px;
  box-shadow:0 16px 48px rgba(0,0,0,.55);
}
#libDrawer[hidden]{display:none}
#libDrawer .libhead{display:flex;justify-content:space-between;align-items:center;font-size:12.5px}
#libDrawer .libhead button{min-width:0;width:28px;height:24px;padding:0;border-radius:6px}
#libDrawer .libtop{display:flex;gap:6px}
#libDrawer .libtop input{flex:1;min-width:0}
#libGrid{display:grid;grid-template-columns:repeat(auto-fill,minmax(158px,1fr));gap:10px}
.libcard{
  position:relative;text-align:left;padding:0;color:inherit;cursor:pointer;
  border:1px solid var(--line);border-radius:8px;overflow:hidden;background:#10141c;
}
.libcard:hover{border-color:var(--acc);transform:translateY(-1px)}
.libcard .th{aspect-ratio:16/9;background:#0b0e14 center/cover no-repeat;position:relative}
.libcard .du{position:absolute;right:4px;bottom:4px;background:rgba(0,0,0,.7);border-radius:4px;padding:1px 5px;font-size:10px;color:#e6eaf2}
.libcard .nm{padding:6px 7px 1px;font-size:11px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.libcard .sb{padding:0 7px 6px;font-size:10px;color:var(--mut)}
.libcard.busy{opacity:.55;pointer-events:none}
.libcard .rm{
  position:absolute;left:4px;top:4px;z-index:2;
  width:24px;height:24px;padding:0;border-radius:6px;border:0;
  background:rgba(0,0,0,.7);color:#fff;font-size:14px;line-height:1;cursor:pointer;opacity:0;min-height:0;
}
.libcard:hover .rm{opacity:1}
.libcard .rm:hover{background:#c0392b}
.libcard .gm{position:absolute;left:4px;bottom:4px;max-width:60%;background:rgba(0,0,0,.7);border-radius:4px;padding:1px 5px;font-size:10px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}

/* ---------- 15. Animate tab (keyframes) ---------- */
#animpanel select{max-width:100%}
.kfrow{display:grid;grid-template-columns:26px minmax(0,1fr) 78px 26px 26px 92px;gap:4px 6px;align-items:center;padding:5px 0;border-top:1px solid var(--line)}
.kfrow .kfl{font-size:11px;color:var(--mut);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.kfrow.anim .kfl{color:var(--fg)}
.kfrow .kfin{width:100%;min-width:0;padding:3px 5px;font-size:11px;min-height:26px}
.kfrow .kfin[type=color]{padding:0;height:25px}
.kfrow .kfin:disabled{opacity:.45}
.kfadd{width:24px;height:24px;min-width:0;padding:0;border-radius:6px;background:var(--field);border:1px solid var(--line);color:#8f9baa;font-size:13px;line-height:1;cursor:pointer}
.kfadd:hover{border-color:var(--acc);background:var(--raised)}
.kfadd.on{color:#ffedb0;border-color:#e0b64a;background:rgba(224,182,74,.18)}
.kfnav{padding:0;min-height:24px;height:24px;font-size:10px}
.kfe{font-size:10.5px;padding:2px;min-height:24px}
.kfstrip{grid-column:1/-1;position:relative;height:20px;background:#0a0f16;border-radius:5px;cursor:pointer;touch-action:none}
.kfspan{position:absolute;left:0;top:0;bottom:0;background:rgba(139,124,246,.2);border-radius:5px;pointer-events:auto}
.kfph{position:absolute;top:0;bottom:0;width:2px;margin-left:-1px;background:#fff;pointer-events:none;z-index:2}
.kfk{position:absolute;top:50%;width:10px;height:10px;margin:-5px 0 0 -5px;transform:rotate(45deg);background:#e0b64a;border:1px solid #6b4b0a;cursor:ew-resize;z-index:3}
.kfk.on{background:#fff;border-color:var(--acc);box-shadow:0 0 0 2px rgba(139,124,246,.6)}
.bar .kfd{position:absolute;bottom:1px;width:7px;height:7px;margin-left:-3px;transform:rotate(45deg);background:#fde68a;border:1px solid #92400e;pointer-events:none;z-index:2}

/* ---------- 16. Misc ---------- */
label.chk.amb{font-size:11px}
/* keep draggable lyric text crisp */
#line,#ov{will-change:transform}
@media(prefers-reduced-motion:reduce){
  *,*::before,*::after{animation-duration:.01ms!important;transition-duration:.01ms!important;scroll-behavior:auto!important}
}

/* ---------- 17. Responsive ---------- */
@media(max-width:1250px){
  :root{--lw:262px;--rw:304px;--th:268px}
  #workspace{gap:6px;padding:6px}
  .tabbody{padding:11px}
  #player{padding:12px 13px 9px}
}
@media(max-width:980px) and (min-width:761px){
  :root{--lw:238px;--rw:282px;--th:252px}
  #topbar{gap:7px;padding:0 10px}
  .tbname{max-width:18vw}
  #rtabs button{font-size:10px;padding-left:5px;padding-right:5px}
}
@media(max-width:760px){
  #qedit{left:16px;right:16px;top:auto;bottom:16px;max-height:74vh}
}

/* ========================================================================== 
   V10 STUDIO — modern desktop editor UI
   One accent, flatter inspector, compact workflow rail, focused canvas,
   organized timeline, and calmer motion. Existing IDs/JS hooks are preserved.
   ========================================================================== */
:root{
  --bg:#090a0d;
  --panel:#0d0f14;
  --panel2:#11141b;
  --panel3:#151922;
  --raised:#1a1f2a;
  --field:#0b0d12;
  --line:#222735;
  --line2:#313849;
  --fg:#f4f6fb;
  --fg2:#c9cfda;
  --mut:#8b93a3;
  --mut2:#626a79;
  --acc:#8b7cf6;
  --acc2:#a89cff;
  --accd:#7466dc;
  --soft:rgba(139,124,246,.14);
  --soft2:rgba(139,124,246,.075);
  --err:#ff6f83;
  --ok:#63d69a;
  --warn:#efb85d;
  --r-lg:14px;
  --r-md:9px;
  --r-sm:7px;
  --nw:192px;
  --rw:360px;
  --th:286px;
  --top:52px;
  --shadow-pop:0 24px 70px rgba(0,0,0,.5),0 8px 24px rgba(0,0,0,.3);
}

html,body{background:var(--bg)}
body{
  color:var(--fg);
  font:12.5px/1.45 Inter,"Segoe UI Variable","Segoe UI",system-ui,sans-serif;
  letter-spacing:-.006em;
}
button,input,select,textarea{letter-spacing:inherit}
::selection{background:rgba(139,124,246,.28);color:#fff}
*{scrollbar-color:#303747 transparent}
::-webkit-scrollbar{width:9px;height:9px}
::-webkit-scrollbar-thumb{background:#2c3341;border:2px solid transparent;background-clip:padding-box;border-radius:99px}
::-webkit-scrollbar-thumb:hover{background:#3a4354;border:2px solid transparent;background-clip:padding-box}
:focus-visible{outline:2px solid rgba(139,124,246,.72);outline-offset:2px}

/* Controls */
button{
  min-height:34px;padding:7px 12px;border:1px solid #333949;border-radius:8px;
  background:#1a1f29;color:#edf0f6;font-size:11.5px;font-weight:600;
  box-shadow:none;transition:background .14s,border-color .14s,color .14s,box-shadow .14s;
}
button:hover:not(:disabled){transform:none;background:#222836;border-color:#454d61;color:#fff;box-shadow:none}
button:active:not(:disabled){transform:none;background:#171b24}
button:disabled{opacity:.38}
button.sec{background:#12151c;border-color:#2a303e;color:#b7becb}
button.sec:hover:not(:disabled){background:#1b202a;border-color:#3b4354;color:#f4f6fb;box-shadow:none}
button.tiny{min-height:30px;padding:5px 10px;font-size:10.5px}
button.link{min-height:0;padding:0;border:0;background:none;color:#a89cff;font-weight:600}
button.link:hover:not(:disabled){background:none;color:#c4bcff;box-shadow:none}
select,input[type=text],input[type=number],textarea,input:not([type]){
  min-height:36px;padding:7px 10px;border:1px solid #2d3341;border-radius:8px;
  background:var(--field);color:#edf0f6;font-size:11.5px;box-shadow:inset 0 1px 0 rgba(255,255,255,.015);
}
select:hover,input:hover,textarea:hover{border-color:#3c4557}
select:focus,input:focus,textarea:focus{outline:none;border-color:var(--accd);box-shadow:0 0 0 3px rgba(139,124,246,.12)}
input[type=checkbox]{border-color:#343b4b;background:#0b0d12}
input[type=checkbox]:checked{background:var(--acc);border-color:var(--acc)}
input[type=range]::-webkit-slider-runnable-track{height:3px;background:#323949}
input[type=range]::-webkit-slider-thumb{width:13px;height:13px;margin-top:-5px;border:2px solid var(--acc);background:#fff;box-shadow:0 1px 5px rgba(0,0,0,.5)}
.note,#status{color:var(--mut)}
.err{color:var(--err)!important}
.eyebrow{display:block;color:#7c8495;font-size:8.5px;font-weight:750;letter-spacing:.18em;line-height:1.2}

/* Top app bar */
#topbar{
  height:var(--top);padding:0 12px 0 14px;gap:9px;background:rgba(13,15,20,.97);
  border-bottom:1px solid var(--line);box-shadow:0 1px 0 rgba(255,255,255,.015);
}
#topbar::before{display:none}
.brand{width:calc(var(--nw) - 20px);gap:9px;font-size:13.5px;font-weight:650;letter-spacing:-.03em;color:#f6f7fb}
.brand b{font-weight:750;color:#b6adff}
#logo{width:27px;height:27px;padding:3px;border-radius:8px;background:#171824;box-shadow:0 0 0 1px #302d4e}
.tbsep{height:20px;background:#282e3a}
.projectchip{display:flex;align-items:center;gap:8px;min-width:0;max-width:min(34vw,480px);padding:5px 9px;border:1px solid #262c39;border-radius:8px;background:#11141a}
.projectdot{width:6px;height:6px;flex:none;border-radius:50%;background:#555d6d}
body:has(#empty[hidden]) .projectdot{background:var(--ok);box-shadow:0 0 0 3px rgba(99,214,154,.09)}
.tbname{max-width:min(30vw,430px);padding:0;border:0;background:none;color:#bbc2cf;font-size:10.5px;font-weight:550}
.tbname:hover{border:0}
#autoNote{color:#6f7787;font-size:9.5px;white-space:nowrap}
#topbar .pshow,#workspaceMenu>summary{min-height:32px;padding:6px 9px;border:1px solid transparent;border-radius:8px;background:transparent;color:#9da5b3;font-size:10.5px}
#topbar .pshow:hover,#workspaceMenu>summary:hover,#workspaceMenu[open]>summary{background:#181c25;border-color:#2b3240;color:#eef1f6}
#topbar .pshow.off{color:#626a78}
.ui-icon{font-size:14px;color:#a89cff}
#workspaceMenu>summary::after{content:"⌄";margin-left:6px;color:#6e7686}
.workspace-menu-pop{padding:10px;background:#141820;border:1px solid #353d4e;border-radius:12px;box-shadow:var(--shadow-pop)}
.workspace-menu-pop .menu-heading{color:#747d8f;font-size:8.5px;letter-spacing:.16em}
.workspace-menu-pop .chk{border-radius:8px}
#goExport{min-height:34px;padding:7px 15px;border-color:#6d5588;background:#49395f;color:#eee6f5;font-weight:650}
#goExport:hover:not(:disabled){background:#594671;border-color:#8667a4;color:#f3ecf8;box-shadow:none}
#wincap{height:100%}
.wc{height:100%;min-height:0;border-radius:0;background:transparent;border:0;color:#7e8796}
.wc:hover:not(:disabled){background:#1b2028;border:0}
.wc.wcx:hover:not(:disabled){background:#c52b3a;color:#fff}

/* Workspace geometry */
#workspace{
  grid-template-columns:var(--nw) minmax(340px,1fr) var(--rw);
  grid-template-rows:minmax(0,1fr) var(--th);
  grid-template-areas:"n c r" "n t t";gap:0;padding:0;background:var(--bg);
}
#paneL,#paneR{display:contents}
#paneC{grid-area:c;min-width:0;background:#090b0f;border:0;border-radius:0;box-shadow:none}
#paneT{grid-area:t;background:#0d1016;border:0;border-top:1px solid var(--line);border-radius:0;box-shadow:none}
body.hideL #paneL{display:contents!important}
body.hideL #workspace{grid-template-columns:var(--nw) minmax(340px,1fr) var(--rw)}
body.hideR #workspace{grid-template-columns:var(--nw) minmax(340px,1fr) 0}
body.hideR #paneR{display:contents!important}
body.hideR #rtabs,body.hideR #tab_media,body.hideR #tab_lyrics,body.hideR [id^="rtab_"],body.hideR #gripR{display:none!important}
#gripL{display:none}
#gripR{position:relative;grid-area:r;align-self:stretch;justify-self:start;top:auto;bottom:auto;left:auto;width:4px;height:auto;z-index:25;background:transparent}
#gripR:hover,#gripR.drag{background:rgba(139,124,246,.55)}
#gripT{height:4px;z-index:26;background:transparent}
#gripT:hover,#gripT.drag{background:rgba(139,124,246,.5)}

/* Workflow rail */
#ltabs{
  grid-area:n;position:relative;display:flex;flex-direction:column;gap:2px;min-width:0;min-height:0;
  padding:14px 10px 12px;overflow-y:auto;overflow-x:hidden;background:#0d0f14;border:0;border-right:1px solid var(--line);
}
#ltabs .navlabel{margin:14px 9px 5px;color:#596170;font-size:8px;font-weight:750;letter-spacing:.18em;text-transform:uppercase}
#ltabs .navlabel:first-child{margin-top:1px}
#ltabs button{
  position:relative;display:flex;align-items:center;gap:9px;width:100%;min-height:43px;padding:6px 8px;
  text-align:left;background:transparent;border:1px solid transparent;border-radius:9px;color:#8d96a5;box-shadow:none;
}
#ltabs button:hover:not(:disabled){background:#141821;border-color:transparent;color:#e1e6ee;box-shadow:none}
#ltabs button.on{background:var(--soft2);border-color:rgba(139,124,246,.16);color:#f0efff;box-shadow:none}
#ltabs button.on::before{content:"";position:absolute;left:-11px;top:10px;bottom:10px;width:3px;border-radius:0 3px 3px 0;background:var(--acc)}
.navicon{display:grid;place-items:center;flex:0 0 28px;width:28px;height:28px;border:0;border-radius:7px;background:#141821;color:#8790a0}
.navicon svg{width:16px;height:16px;fill:none;stroke:currentColor;stroke-width:1.8;stroke-linecap:round;stroke-linejoin:round}
#ltabs button:hover .navicon{color:#c2a9dc;background:#2b2335;transform:translateY(-1px)}
#ltabs button.on .navicon{background:rgba(139,124,246,.13);color:#b6adff}
.navcopy{display:flex;flex-direction:column;gap:0;min-width:0;flex:1}
.navcopy b{font-size:11px;font-weight:650;line-height:1.35;white-space:nowrap}
.navcopy small{color:#626b7b;font-size:8.5px;line-height:1.25;white-space:nowrap}
#ltabs button.on .navcopy small{color:#877fb5}
.navstep{display:grid;place-items:center;width:17px;height:17px;flex:0 0 17px;border-radius:99px;background:#171b23;color:#687182;font-size:8px;font-weight:700}
#ltabs button.on .navstep{background:var(--acc);color:#12121a}
.railfoot{margin-top:auto;padding:14px 2px 0;border-top:1px solid #171b23}
.railfootTitle{margin:0 7px 5px;color:#5f6776;font-size:8px;font-weight:750;letter-spacing:.15em;text-transform:uppercase}
#ltabs .railfoot button{min-height:32px;margin-top:5px;padding:5px 8px;background:transparent;border-color:transparent;color:#858e9d;font-size:10px}
#ltabs .railfoot button:hover{background:#151923;border-color:#242a36;color:#e8ecf2}
#ltabs .railfoot button>span{margin-left:auto;color:#555e6d;font-size:8px}
.railtip{display:flex;align-items:center;justify-content:center;gap:6px;margin-top:9px;color:#565e6d;font-size:8px;white-space:nowrap}
.railtip i{width:5px;height:5px;border-radius:50%;background:var(--ok)}

/* Contextual inspector */
#rtabs{
  grid-area:r;position:relative;z-index:8;display:block;height:88px;min-width:0;overflow:visible;
  padding:14px 18px 12px;background:#10131a;border:0;border-left:1px solid var(--line);border-bottom:1px solid var(--line);
}
#rtabs>button{display:none!important}
.inspectorHeading .eyebrow,#inspectorEyebrow{display:block;margin-bottom:4px;color:#8078ba;font-size:8px;font-weight:750;letter-spacing:.16em;line-height:1.2}
#inspectorTitle{margin:0 0 2px;color:#f1f3f8;font-size:17px;font-weight:680;letter-spacing:-.035em;line-height:1.12}
#inspectorDesc{margin:0;color:#747d8d;font-size:9.5px;line-height:1.35;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
#workspace #tab_media,#workspace #tab_lyrics,#workspace [id^="rtab_"].tabbody{
  grid-area:r;align-self:stretch;min-width:0;min-height:0;height:auto;margin-top:88px;padding:14px 16px 22px;
  overflow-y:auto;overflow-x:hidden;background:#0f1218;border:0;border-left:1px solid var(--line);border-radius:0;
}
#workspace #tab_lyrics.tabbody.flexcol{display:flex;flex-direction:column;gap:10px}
#workspace .sect{
  margin:0;padding:13px 2px 14px;background:transparent;border:0;border-bottom:1px solid #222734;border-radius:0;
}
#workspace .sect:first-child{padding-top:2px}
#workspace .sect:last-child{margin-bottom:0;border-bottom:0}
#workspace .sect h3{margin:0 0 10px;color:#cbd1db;font-size:10px;font-weight:720;letter-spacing:.035em;text-transform:uppercase}
#workspace .sect h3::before{display:none}
#workspace .sect .note{font-size:9.5px;line-height:1.5}
#workspace .fgrid,#workspace .xgrid{gap:9px}
#workspace .fgrid>label,#workspace .xgrid>label{gap:5px;color:#979fad;font-size:9.5px;font-weight:550}
#workspace .btnrow{gap:6px;margin-top:10px}
#workspace .btnrow:first-child{margin-top:0}
#tab_media .sect:first-child{padding:0 0 14px}
#tab_media .sect:first-child .btnrow{display:grid;grid-template-columns:1fr 1fr;gap:7px}
#tab_media .sect:first-child #vidBtn{grid-column:1/-1;min-height:39px;background:#49395f;border-color:#6d5588;color:#eee6f5;font-weight:650}
#tab_media .sect:first-child #vidBtn:hover{background:#594671;border-color:#8667a4}
#tab_media #vidAddBtn,#tab_media #musBtn{background:#151922}
#tab_media #vnote{padding-top:1px}
#onlineLyrics{padding:11px;background:#11151c;border:1px solid #262c39;border-radius:9px}
details.adv>summary,details.lyrbox>summary{color:#9b94c7;font-size:9.5px;font-weight:600}
.lyrbox{padding:9px;background:#11151c;border:1px solid #262c39;border-radius:9px}

/* Lyrics */
.lytools{position:relative;padding:0;background:#11151c;border:1px solid #252b38;border-radius:10px;overflow:hidden}
.lytools::before{content:"LYRIC TOOLS";display:block;padding:9px 10px 7px;color:#696f82;font-size:7.5px;font-weight:750;letter-spacing:.16em;border-bottom:1px solid #222735}
.lytools .row{padding:8px 9px;border-bottom:1px solid #202532;gap:5px}
.lytools .row:last-child{border:0}
.lytools .row .gl{flex:0 0 100%;margin-bottom:1px;color:#777f8f;font-size:7.5px}
.lytools .row label{font-size:9px;color:#9ca4b2}
.lytools .row button{font-size:9.5px}
#cues{gap:6px;padding:0;overflow:visible}
.cue{padding:8px;background:#11151c;border:1px solid #252b38;border-radius:9px;outline:0}
.cue:hover{background:#151a23;border-color:#343c4c}
.cue.on{background:rgba(139,124,246,.075);border-color:#504873;outline:0}
.cue.sel{background:rgba(239,184,93,.065)!important;border-color:rgba(239,184,93,.42)!important;outline:0}
.cue textarea{background:#0b0e13;border-color:#252b38}
#selbar{background:rgba(139,124,246,.075);border-color:rgba(139,124,246,.18);border-radius:9px}
#confbar{background:#11151c}

/* Style / FX / animate */
#rtab_style>.sect{padding:0 0 13px;margin-bottom:0;background:transparent;border:0;border-bottom:1px solid #222734;border-radius:0}
#rtab_style>.sect+ .sect{padding-top:13px}
#ptabs{top:-14px;margin:0 -16px 12px;padding:8px 12px;background:#0f1218;border:0;border-bottom:1px solid var(--line);border-radius:0;gap:4px}
#ptabs button{min-height:28px;padding:5px 8px;background:transparent;border-color:transparent;color:#767f8f;font-size:9.5px}
#ptabs button.on{background:rgba(139,124,246,.09);border-color:rgba(139,124,246,.16);color:#c5beff;box-shadow:none}
#ptabs button:hover:not(:disabled){background:#171c25;border-color:transparent}
.pgroup{gap:9px}
.psec{gap:9px 9px;padding:11px;background:#11151c;border:1px solid #252b38;border-radius:10px;margin:0}
.psec .head{color:#8f97a7;font-size:8.5px}
.psec label.chk{background:#0d1016;border-color:#232936}
.psec label.chk:hover{background:#141923}
.psec output{background:#0b0e13;border-color:#29303d;color:#b8b1f5}
.pnote{padding:9px;background:#11151c;border:1px solid #252b38;border-radius:9px}
#rtab_anim #animhelp{background:#11151c;border-color:#252b38;border-radius:10px}
#rtab_export>.row{position:sticky;bottom:-22px;z-index:6;margin:0 -16px;padding:11px 16px 13px;background:rgba(15,18,24,.96);border-top:1px solid #242a37;backdrop-filter:blur(12px)}
#rtab_export #export{flex:1;min-height:38px;background:var(--acc);border-color:var(--acc);color:#12121a;font-weight:750}
#rtab_export #export:hover:not(:disabled){background:var(--acc2);border-color:var(--acc2)}
#rtab_export #estatus{padding:4px 1px 10px}
#qsect{margin-top:8px!important}

/* Canvas */
.centerbar{height:48px;flex:none;display:flex;align-items:center;justify-content:space-between;padding:0 16px;background:#0d1016;border-bottom:1px solid #1f2430}
.centerbar h2{margin:1px 0 0;font-size:12px;font-weight:680;letter-spacing:-.02em;color:#dfe3eb}
.previewbadge{display:flex;align-items:center;gap:6px;padding:4px 8px;border:1px solid #252b37;border-radius:99px;background:#11151c;color:#747c8b;font-size:8px;font-weight:650;letter-spacing:.04em}
.previewbadge i{width:5px;height:5px;border-radius:50%;background:var(--ok);box-shadow:0 0 0 3px rgba(99,214,154,.06)}
#player{gap:8px;padding:12px 14px 10px;background:#090b0f}
#stagerow{gap:8px}
#stagewrap{border:1px solid #1f2530;border-radius:11px;background:#050608;box-shadow:0 24px 70px rgba(0,0,0,.32),inset 0 0 0 1px rgba(255,255,255,.01)}
#stage{border-radius:8px;box-shadow:0 12px 42px rgba(0,0,0,.45)}
.sbar{width:28px;border:1px solid #222834;border-radius:8px;background:#0f1218;color:#6f7787}
.sbar:hover{color:#b9b1ff;border-color:#3a3557;background:#131722}
#ctrl{gap:6px;padding:6px;margin:0;background:#10131a;border:1px solid #242a36;border-radius:10px}
#ctrl button{min-height:31px;background:transparent;border-color:transparent;color:#929ba9;font-size:9.5px}
#ctrl button:hover{background:#1a1f29;border-color:#2c3341;color:#eef1f6}
#ctrl #play{min-width:68px;background:var(--acc);border-color:var(--acc);color:#12121a;border-radius:8px;font-weight:750}
#ctrl #play:hover:not(:disabled){background:var(--acc2);border-color:var(--acc2);color:#12121a}
#ctrl #time{min-width:90px;color:#b7beca;font-size:9.5px}
#ctrl #seek{height:16px}
#posnote{margin:0;padding:0 2px;color:#5f6776;font-size:8.5px;line-height:1.4}
#empty{gap:8px;padding:24px;text-align:center;background:radial-gradient(circle at 50% 42%,rgba(139,124,246,.055),transparent 45%)}
#empty .emptyicon{display:grid;place-items:center;width:44px;height:44px;margin-bottom:4px;border:1px solid rgba(139,124,246,.2);border-radius:13px;background:rgba(139,124,246,.08);color:#a89cff;font-size:14px;padding-left:2px}
#empty h3{margin:0;color:#e6e9ef;font-size:15px;font-weight:650;letter-spacing:-.025em}
#empty p{margin:0 0 4px;color:#78808f;font-size:10px}
#empty small{margin-top:5px;color:#515866;font-size:8.5px}
#empty #emptyRow{margin:0}
#empty #emptyRow button{min-height:33px;padding:6px 12px}
#empty #emptyBtn{background:var(--acc);border-color:var(--acc);color:#12121a}

/* Timeline */
.tlheading{height:44px;flex:none;display:flex;align-items:center;gap:12px;padding:0 12px;border-bottom:1px solid #1e2430;background:#0f1218}
.tlheading h2{margin:1px 0 0;font-size:11.5px;font-weight:700;letter-spacing:-.02em;color:#d8dde6}
.tlheading #tlnote{flex:1;min-width:0;margin:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;color:#596170;font-size:8.5px}
.historytools{display:flex;gap:4px;margin-left:auto}
.historytools button{min-height:27px;color:#7f8897;font-size:9px}
#tlbar{position:relative;z-index:18;display:flex;align-items:center;gap:5px;flex:none;min-height:43px;padding:6px 10px;overflow:visible;background:#10131a;border-bottom:1px solid var(--line)}
#tlbar>.grp{display:flex;align-items:center;gap:4px;padding:0;background:transparent;border:0}
#tlbar .gl{font-size:7px;color:#626b7b;letter-spacing:.13em;font-weight:750}
#tlbar button.tiny{min-height:29px;padding:5px 9px;font-size:9.5px}
#tlbar .mainactions{padding-right:8px;border-right:1px solid #222834;margin-right:3px}
#tlbar .mainactions #tlSplit{background:rgba(139,124,246,.09);border-color:rgba(139,124,246,.2);color:#c4bdff}
#tlbar kbd{margin-left:4px;padding:1px 4px;border:1px solid #3b3658;border-radius:4px;background:rgba(139,124,246,.07);color:#8e85c7;font-size:7px;font-family:inherit}
.tlmenu{position:relative;flex:none}
.tlmenu>summary{display:flex;align-items:center;gap:6px;min-height:29px;padding:5px 9px;list-style:none;cursor:pointer;user-select:none;border:1px solid #262d3a;border-radius:7px;background:#121620;color:#939cab;font-size:9.5px;font-weight:650;transition:background .14s,border-color .14s,color .14s}
.tlmenu>summary::-webkit-details-marker{display:none}
.tlmenu>summary>span{color:#5e6777;font-size:10px;transition:transform .16s}
.tlmenu>summary:hover{background:#181d27;border-color:#353e4e;color:#e7ebf2}
.tlmenu[open]>summary{background:rgba(139,124,246,.085);border-color:rgba(139,124,246,.22);color:#c8c2ff}
.tlmenu[open]>summary>span{transform:rotate(180deg);color:#a89cff}
.tlmenu>.grp{position:absolute;top:calc(100% + 7px);left:0;z-index:100;display:flex;flex-direction:column;align-items:stretch;gap:6px;min-width:218px;max-width:310px;padding:10px;background:#141820;border:1px solid #333c4d;border-radius:11px;box-shadow:var(--shadow-pop)}
.tlmenu>.grp button{width:100%;text-align:left;min-height:31px;background:#181d27;border-color:#293140;font-size:10px}
.tlmenu>.grp button:hover{background:#202633;border-color:#3b4558;color:#fff}
.tlmenu>.grp .gl{padding:0 2px 3px;color:#737c8d;font-weight:700}
.tlmenu>.grp label{display:flex;flex-direction:column;align-items:stretch;gap:4px;width:100%;font-size:9px}
.tlmenu>.grp label>span{display:flex;align-items:center;gap:5px}
.tlmenu>.grp label input{width:72px}
.tlmenu>.grp select{max-width:none;width:100%;min-height:32px}
.fade-control>span{justify-content:space-between;color:#c7d0df}
.fade-control output{color:#c8c0ff;font-size:10px;font-weight:650}
.tlmenu>.grp label.fade-control input[type=range]{width:100%;min-width:0}
.tlmenu .menusep{height:1px;margin:2px 0;background:#252c38}
.tlmenu .menunote{margin:1px 0 0;color:#6b7383;font-size:8.5px;line-height:1.45}
#tlbar .zoomtools{margin-left:auto;padding-left:9px;border-left:1px solid #222834}
#tlbar .zoomtools button{min-width:27px;padding:4px 6px;font-size:12px}
#tlbar #tlz{width:82px}
#trkbar{padding:5px 10px 4px;gap:5px;background:#0f1218;border-bottom:1px solid #202632}
#trkbar .tchip{border-radius:7px;background:#0b0e13;border-color:#242b37}
#trkbar .tchip .tname{font-size:9px}
#tlLegend{padding:3px 11px 4px;color:#5d6575}
#tlscroll{padding:8px 10px 11px;background:#090b10}
#tl{border-radius:10px;overflow:hidden;border-color:#202632}
.tlrow{border-bottom-color:#202632}
.tlname{background:#10141b;color:#697284;font-size:8px;border:1px solid #222a36}
.trk[data-trk=video] .tlname{background:rgba(var(--t-video-rgb),.07);border-color:rgba(var(--t-video-rgb),.2);color:#86abd4}
.trk[data-trk=audio] .tlname{background:rgba(var(--t-music-rgb),.07);border-color:rgba(var(--t-music-rgb),.2);color:#69bfd1}
.trk[data-trk=text] .tlname{background:rgba(var(--t-text-rgb),.07);border-color:rgba(var(--t-text-rgb),.2);color:#aea2f2}
.lane{background:#0a0d12;border:1px solid rgba(255,255,255,.015)}
.trk[data-trk=text] .lane{background:linear-gradient(180deg,rgba(var(--t-text-rgb),.05),rgba(var(--t-text-rgb),.012))}
.trk[data-trk=audio] .lane{background:linear-gradient(180deg,rgba(var(--t-music-rgb),.04),rgba(var(--t-music-rgb),.01))}
.trk[data-trk=video] .lane{background:linear-gradient(180deg,rgba(var(--t-video-rgb),.04),rgba(var(--t-video-rgb),.01))}
#laneR{background:#0d1016;border-bottom:1px solid #202632}
.tick{border-left-color:#29303d;color:#596170}
#ph{background:var(--acc);box-shadow:0 0 7px rgba(139,124,246,.55)}
#ph::before{border-top-color:var(--acc)}

/* Dialogs and drawers */
.pjbox,#kbmodal .box,#qedit,#mmenu,.workspace-menu-pop{background:#141820;border:1px solid #343d4e;border-radius:12px;box-shadow:var(--shadow-pop)}
#libDrawer{top:62px;right:372px;width:min(680px,calc(100vw - 424px));height:min(690px,calc(100vh - 78px));background:#11151c;border:1px solid #343d4e;border-radius:12px;box-shadow:var(--shadow-pop)}
#libDrawer .libhead{height:46px;padding:0 14px;border-bottom:1px solid #242a37;font-size:12px}
#libDrawer #libGrid{padding:10px}
#toast{border:1px solid #3b4456;border-radius:9px;background:#1b2029;box-shadow:var(--shadow-pop)}

/* Responsive rail: compact icon mode before the canvas gets cramped */
@media(min-width:1500px){:root{--nw:202px;--rw:382px}.navcopy small{font-size:9px}#inspectorDesc{font-size:10px}}
@media(max-width:1280px){
  :root{--nw:156px;--rw:344px;--th:276px}
  .brand{width:48px}.brand>span,.brand+.tbsep{display:none}
  #ltabs{padding:12px 8px;overflow:visible}
  #ltabs .navlabel{display:none}
  #ltabs button{justify-content:flex-start;min-height:43px;padding:6px 8px}
  #ltabs button.on::before{left:-9px;top:9px;bottom:9px}
  .navcopy{display:flex}
  .navcopy small,.navstep,.railfootTitle,.railtip{display:none}
  .navicon{flex-basis:30px;width:30px;height:30px}
  .railfoot{padding-top:10px}
  #ltabs .railfoot button{justify-content:center;min-height:34px;padding:5px;font-size:0}
  #projBtn::before{content:"▤";font-size:15px}
  #libHandle::before{content:"M";font-size:11px;font-weight:750}
  #ltabs .railfoot button>span{display:none}
  #libDrawer{right:356px;width:calc(100vw - 438px)}
}
@media(max-width:1060px){
  :root{--rw:322px;--th:264px}
  #autoNote{display:none}
  #workspaceMenu>summary{width:32px;padding:6px;font-size:0}
  #workspaceMenu>summary::before{content:"•••";font-size:13px;letter-spacing:1px}
  #workspaceMenu>summary::after{display:none}
  #topbar{gap:7px}.projectchip{max-width:30vw}
  #libDrawer{right:334px;width:calc(100vw - 410px)}
}
@media(max-width:900px){
  #workspace{grid-template-columns:var(--nw) minmax(0,1fr);grid-template-areas:"n c" "n t"}
  #rtabs{position:absolute;z-index:45;right:0;top:0;bottom:0;width:min(var(--rw),calc(100vw - var(--nw) - 18px));height:auto;border-left:1px solid #353d4d;box-shadow:-18px 0 52px rgba(0,0,0,.44)}
  #workspace #tab_media,#workspace #tab_lyrics,#workspace [id^="rtab_"].tabbody{position:absolute;z-index:44;right:0;top:88px;bottom:0;width:min(var(--rw),calc(100vw - var(--nw) - 18px));height:auto;margin:0;border-left:1px solid #353d4d;box-shadow:-18px 0 52px rgba(0,0,0,.44)}
  #gripR{display:none}
  body.hideR #workspace{grid-template-columns:var(--nw) minmax(0,1fr)}
  #libDrawer{left:80px;right:10px;width:auto;height:calc(100vh - 78px)}
  #topbar .pshow>span:last-child{display:none}
}
@media(max-width:650px){
  :root{--nw:58px;--th:252px;--top:50px}
  #topbar{padding:0 7px;gap:5px}.brand{width:37px}#logo{width:26px;height:26px}.projectchip{padding:4px 7px}.projectdot{display:none}.tbname{max-width:28vw;font-size:9px}
  #goExport{padding:6px 9px;font-size:9.5px}#topbar .pshow{padding:5px 6px}
  #ltabs{padding:10px 5px}#ltabs button{padding:5px;min-height:40px}.navicon{width:28px;height:28px}#ltabs .navcopy,#ltabs .navstep{display:none}
  .centerbar{height:44px;padding:0 10px}.centerbar h2{font-size:11px}.previewbadge{font-size:7.5px;padding:3px 6px}
  #player{padding:8px 7px 7px}.sbar{display:none}#ctrl{gap:2px;padding:5px}#ctrl #posReset,#ctrl #posInfo{display:none}#ctrl #fs{font-size:0;width:28px}#ctrl #fs::after{content:"⛶";font-size:15px}#ctrl #play{min-width:51px}#time{min-width:75px!important;font-size:8.5px!important}#posnote{display:none}
  .tlheading{height:40px;padding:0 8px}.tlheading #tlnote{display:none}.historytools button{font-size:8.5px;padding:4px 6px}
  #tlbar{padding:6px 6px;gap:3px;overflow-x:auto;overflow-y:visible;min-height:40px}#tlbar .mainactions{padding-right:4px}#tlbar .gl{display:none}.tlmenu>summary{padding:4px 7px;font-size:8.5px}#tlSplit kbd{display:none}
  .tlmenu>.grp{position:fixed;left:64px;top:auto;bottom:10px;max-height:60vh;overflow:auto}
  #tlbar .zoomtools{padding-left:4px}#tlbar #tlz{display:none}
  #rtabs,#workspace #tab_media,#workspace #tab_lyrics,#workspace [id^="rtab_"].tabbody{width:calc(100vw - 64px)}
  #workspace #tab_media,#workspace #tab_lyrics,#workspace [id^="rtab_"].tabbody{padding:12px}
  #ptabs{top:-12px;margin-left:-12px;margin-right:-12px}
  #libDrawer{left:64px;top:58px;height:calc(100vh - 66px)}
  #empty{padding:14px}#empty p{font-size:9.5px}#empty small{display:none}#empty h3{font-size:14px}
}
@media(max-height:760px) and (min-width:901px){:root{--th:242px}#ltabs button{min-height:39px}#ltabs .navlabel{margin-top:8px}.navcopy small{display:none}.railfoot{padding-top:7px}.railtip{display:none}}
@media(prefers-reduced-motion:reduce){.tlmenu>summary>span{transition:none}}

/* ========================================================================== 
   V11 / STUDIO REFINEMENT
   Purpose: readability, spatial hierarchy, calmer motion, command discovery,
   and a distraction-free preview. Intentionally keeps all legacy UI hooks.
   ========================================================================== */
:root{
  --bg:#080a0e;--panel:#0f1218;--panel2:#11151d;--raised:#1b202b;
  --field:#0d1017;--line:#262d39;--line2:#374052;
  --fg:#dddce5;--fg2:#bdbbc9;--mut:#9593a4;--mut2:#797385;
  --acc:#9582bb;--acc2:#b6a3d3;--accd:#776296;
  --nw:210px;--rw:366px;--th:330px;--top:58px;
  --shadow-pop:0 28px 80px rgba(0,0,0,.65),0 8px 24px rgba(0,0,0,.3)
}
body{background:#080a0e;font-size:12px;line-height:1.52;letter-spacing:0}
#topbar{
  padding:0 18px;gap:11px;
  background:linear-gradient(180deg,#12151c 0%,#0d0f15 100%);
  border-color:#262c37
}
.brand{width:calc(var(--nw) - 28px);font-size:14px;font-weight:680}
#logo{width:30px;height:30px;background:#1a1c29;border-radius:10px}
.projectchip{background:#171b23;border-color:#2c3340;padding:7px 11px;border-radius:9px}
.projectdot{width:7px;height:7px}
.tbname{font-size:11.5px;color:#ccd2df}
#goExport{height:36px;padding:7px 18px;font-size:11.5px;border-radius:9px}
#topbar .pshow,#workspaceMenu>summary{font-size:11px}
#paletteLaunch{
  display:inline-flex;align-items:center;gap:10px;min-width:166px;max-width:205px;
  min-height:34px;padding:7px 10px;border:1px solid #303746;border-radius:9px;
  background:#161a22;color:#9ca5b5;font-size:11px;font-weight:550;box-shadow:none
}
#paletteLaunch:hover{background:#222633;border-color:#535b72;color:#f3f4fa}
#paletteLaunch .searchglyph{font-size:15px;line-height:1;color:#a49aff}
#paletteLaunch kbd{
  margin-left:auto;padding:2px 5px;background:#222632;border:1px solid #393f50;
  border-radius:5px;color:#abb2c1;font-size:9px;line-height:1.4
}
#workspace{background:#090b10}
#ltabs{padding:18px 11px 14px;background:#101319;border-right-color:#252b36}
#ltabs .navlabel{margin:17px 10px 8px;font-size:9px;letter-spacing:.14em;color:#717b8a}
#ltabs button{min-height:47px;gap:10px;padding:7px 9px;border-radius:10px}
#ltabs button:hover:not(:disabled){background:#1b202a;color:#f4f5fa}
#ltabs button.on{
  background:linear-gradient(105deg,rgba(149,130,187,.16),rgba(149,130,187,.045));
  border-color:rgba(149,130,187,.23);color:#e3dbea
}
#ltabs button.on::before{left:-12px;top:12px;bottom:12px;width:3px}
.navicon{width:31px;height:31px;flex-basis:31px;background:#211d2b;color:#9d87b5;border-radius:9px;transition:background .18s,color .18s,transform .18s}
.navicon svg{width:18px;height:18px}
#ltabs button.on .navicon{background:#31283f;color:#c0a8d9}
.navcopy b{font-size:11.5px}.navcopy small{font-size:9px;color:#7f8898;margin-top:1px}
#ltabs button.on .navcopy small{color:#b2a9e0}
.navstep{background:#212632;color:#a0a8b8}
.railfoot{border-color:#29303a;padding-top:16px}
.railfootTitle{font-size:9px;color:#7d8697}
#ltabs .railfoot button{font-size:10.5px;min-height:36px}
.railtip{color:#778192;font-size:9px}
#rtabs{height:96px;padding:18px 20px 12px;background:#12151c;border-color:#292f3a}
#inspectorEyebrow{font-size:9px;color:#aaa0fe;letter-spacing:.14em}
#inspectorTitle{font-size:19px;letter-spacing:-.045em;margin:0 0 4px}
#inspectorDesc{font-size:10.5px;color:#8a94a6}
#workspace #tab_media,#workspace #tab_lyrics,#workspace [id^="rtab_"].tabbody{
  margin-top:96px;padding:19px 18px 24px;background:#11141b;border-color:#292f3a
}
#workspace .sect{padding:16px 0 18px;border-color:#2c3240}
#workspace .sect:first-child{padding-top:1px}
#workspace .sect h3{
  margin:0 0 13px;color:#d4d9e4;font-size:10.5px;font-weight:700;
  letter-spacing:.065em;text-transform:uppercase
}
#workspace .fgrid,#workspace .xgrid{gap:12px}
#workspace .fgrid>label,#workspace .xgrid>label{gap:6px;color:#aeb6c6;font-size:10.5px}
#workspace .sect .note{font-size:10px;color:#8a93a3;line-height:1.6}
#workspace .btnrow{gap:8px;margin-top:12px}
button{border-radius:9px;font-size:11.5px;min-height:36px;padding:8px 12px}
button.sec{background:#1a1e27;color:#c4cad6;border-color:#353c4b}
button.sec:hover:not(:disabled){background:#272c38;border-color:#50596a;color:#fff}
button.tiny{min-height:31px;font-size:10.5px}
button:focus-visible{outline:2px solid rgba(170,158,255,.78);outline-offset:1px}
select,input[type=text],input[type=number],textarea,input:not([type]){
  min-height:37px;font-size:11.5px;background:#0e1118;border-color:#343c4b;border-radius:9px
}
input[type=range]::-webkit-slider-thumb{background:#b6a3cd}
label.chk{border-radius:9px}
#tab_media .sect:first-child #vidBtn{min-height:42px;font-size:12px}
#tab_media #vidAddBtn,#tab_media #musBtn{min-height:36px}
#ptabs{top:-19px;margin:-1px -18px 16px;padding:11px 13px;gap:6px;background:#11141b;border-color:#282e3b}
#ptabs button{min-height:32px;font-size:10px}
.psec{padding:14px;border-color:#303746;background:#171b23;border-radius:12px;gap:11px}
.psec .head{font-size:9.5px;color:#acb5c5}
.pnote{padding:12px;line-height:1.5}
#workspace #tab_lyrics.tabbody.flexcol{gap:13px}
.lytools{border-radius:12px;border-color:#313848;background:#171b24}
.lytools::before{padding:12px 12px 10px;color:#9aa3b3;font-size:9px;letter-spacing:.12em}
.lytools .row{padding:10px;gap:7px}
.lytools .row .gl{font-size:8.5px;color:#a5adba}
.cue{padding:11px;border-radius:10px;border-color:#333a49;background:#171b24}
.cue:hover{background:#202632;border-color:#50586a}
.cue.on{background:#211f33;border-color:#7166bf}
.cue textarea{background:#0e1117}
/* A quieter, larger preview that looks like a dedicated monitor. */
#paneC{background:#0b0d13}
.centerbar{
  min-height:55px;height:55px;padding:0 18px;
  background:linear-gradient(180deg,#151820,#101319);border-color:#292f3a
}
.centerbar h2{font-size:13px;color:#f1f3f8;font-weight:700}
.centerbar .eyebrow{font-size:9px;color:#a99ffc;letter-spacing:.12em}
.center-actions{display:flex;align-items:center;gap:8px}
.previewbadge{min-height:28px;padding:5px 10px;color:#afb8c7;background:#1a2028;border-color:#303845;font-size:9px}
.previewbadge i{width:6px;height:6px}
#focusPreview{
  display:inline-flex;align-items:center;gap:7px;min-height:29px;padding:5px 11px;
  background:#1c202a;color:#bfc7d7;border:1px solid #343b4c;border-radius:8px;font-size:10.5px
}
#focusPreview svg{width:14px;height:14px;stroke:currentColor;stroke-width:1.8;fill:none;stroke-linecap:round;stroke-linejoin:round}
#focusPreview:hover{color:#fff;background:#292d3b;border-color:#5b557d}
#focusPreview[aria-pressed=true]{color:#d9d2ff;border-color:#766ac8;background:#262139}
#player{padding:18px 20px 14px;gap:11px;background:radial-gradient(ellipse at 50% 35%,#171a24 0%,#0b0d13 63%)}
#stagewrap{
  border:1px solid #333b4a;border-radius:14px;
  box-shadow:0 22px 64px rgba(0,0,0,.45),0 0 0 4px rgba(255,255,255,.015)
}
#stage{border-radius:11px}
.sbar{width:30px;background:#171a23;border-color:#303746;border-radius:10px}
#ctrl{padding:8px 10px;border:1px solid #323948;border-radius:12px;background:#181c26;gap:9px}
#ctrl button{min-height:34px;font-size:10px}
#ctrl #play{min-width:76px;background:#49395f;border-color:#6d5588;color:#eee6f5}
#ctrl #play:hover:not(:disabled){background:#594671}
#ctrl #seek{min-width:60px}
#ctrl #time{font-size:10.5px;color:#e1e3ea}
#posnote{font-size:9px;color:#8b93a2}
#empty{
  padding:28px 24px;gap:12px;
  background:radial-gradient(circle at 50% 25%,rgba(139,124,246,.14),transparent 58%)
}
#empty .emptyicon{
  width:66px;height:66px;margin-bottom:10px;border-radius:21px;font-size:21px;
  background:linear-gradient(140deg,#2b254b,#191a29);border:1px solid #60528f;
  box-shadow:0 12px 42px rgba(89,71,177,.2)
}
#empty h3{font-size:20px;font-weight:700;letter-spacing:-.04em;color:#f5f4ff}
#empty p{font-size:11.5px;color:#b2bac8;max-width:330px;line-height:1.65}
#empty #emptyRow{gap:9px}
#empty #emptyRow button{min-height:38px;padding:8px 15px}
#empty small{font-size:10px;color:#919aac}
#paneT{background:#10141b;border-top-color:#303743}
.tlheading{height:49px;padding:0 17px;background:#171a23;border-bottom-color:#2c3341}
.tlheading h2{font-size:12.5px;color:#e8ebf4}
.tlheading #tlnote{font-size:9.5px;color:#858e9d}
#tlbar{padding:8px 12px;min-height:54px;background:#13171f;border-color:#2c3341;gap:7px}
#tlbar .tlmenu>summary{min-height:31px;border-radius:8px;font-size:10px}
#tlbar .mainactions button{min-height:31px}
#trkbar{padding:7px 14px;background:#151922;border-color:#282f3d}
#tlscroll{padding:10px 14px 14px;background:#0c0f15}
#tl{border:1px solid #343b4b;border-radius:10px}
.tlname{color:#9da7b7!important;font-size:9px;background:#171c25}
.lane{border-color:#222a35}
#laneR{background:#171a22}
.tick{font-size:9px;color:#8791a1}
#ph{box-shadow:0 0 11px rgba(139,124,246,.65)}
/* Focus mode uses the SAME canvas; editor and data remain mounted. */
body.focus-editor #workspace{
  grid-template-columns:minmax(0,1fr)!important;
  grid-template-rows:minmax(0,1fr)!important;
  grid-template-areas:"c"!important
}
body.focus-editor #ltabs,body.focus-editor #rtabs,
body.focus-editor #tab_media,body.focus-editor #tab_lyrics,
body.focus-editor #workspace [id^="rtab_"].tabbody,
body.focus-editor #paneT,body.focus-editor #gripR,body.focus-editor #gripL{display:none!important}
body.focus-editor #paneC{grid-area:c;min-height:0;min-width:0}
body.focus-editor #player{padding:22px 28px}
body.focus-editor .centerbar{padding:0 26px}
/* Command palette. Keyboard-first, with a full accessible click path. */
#commandPalette{position:fixed;inset:0;z-index:2147483500;display:flex;align-items:flex-start;justify-content:center;padding:clamp(50px,13vh,145px) 16px 24px;background:rgba(3,5,11,.77);backdrop-filter:blur(9px)}
.command-sheet{
  width:min(580px,100%);max-height:min(650px,78vh);display:flex;flex-direction:column;overflow:hidden;
  border:1px solid #4b5163;border-radius:17px;background:#161a23;
  box-shadow:0 34px 120px rgba(0,0,0,.75),inset 0 1px 0 rgba(255,255,255,.055)
}
.command-search{display:flex;align-items:center;gap:12px;padding:15px 18px;border-bottom:1px solid #303848}
.command-search svg{width:20px;height:20px;flex:none;fill:none;stroke:#b5aaff;stroke-width:1.8;stroke-linecap:round}
#commandInput{height:38px;min-height:0;flex:1;padding:4px;border:0!important;border-radius:0;background:transparent!important;box-shadow:none!important;font-size:15px;color:#f3f4fb;outline:0}
#commandInput::placeholder{color:#7d8799}
.command-search kbd,.command-foot kbd{padding:3px 6px;border:1px solid #414959;border-radius:5px;background:#272d38;color:#929dae;font-size:10px}
.command-results{min-height:0;overflow:auto;padding:10px}
.command-title{padding:9px 10px 5px;text-transform:uppercase;font-size:9px;letter-spacing:.13em;color:#818b9d;font-weight:750}
.command-item{
  display:flex;align-items:center;gap:12px;width:100%;min-height:52px;margin:3px 0;padding:9px 11px;
  text-align:left;color:#d3d9e6;border:1px solid transparent;border-radius:10px;background:transparent;box-shadow:none
}
.command-item:hover:not(:disabled),.command-item.active{
  background:#282739;border-color:#635a96;color:#fff;box-shadow:none
}
.command-item:disabled{opacity:.35}
.command-ico{display:grid;place-items:center;flex:0 0 31px;height:31px;border:1px solid #394054;border-radius:8px;background:#222635;color:#bdb3ff;font-size:14px}
.command-copy{min-width:0;display:flex;flex-direction:column;gap:1px}
.command-copy b{font-size:12px;font-weight:650;line-height:1.35}
.command-copy small{font-size:10px;color:#929bad;line-height:1.3}
.command-arrow{margin-left:auto;color:#a89fff;font-size:16px}
.command-empty{padding:28px 15px;text-align:center;color:#a2abbc;font-size:11px}
.command-foot{display:flex;align-items:center;gap:8px;padding:11px 17px;border-top:1px solid #303848;color:#8690a2;font-size:10px}
.command-foot .cfootright{margin-left:auto}
@media(max-width:1280px){:root{--nw:156px;--rw:344px;--th:312px}.brand{width:47px}#ltabs button{min-height:45px}#paletteLaunch{min-width:36px;width:36px;padding:5px;justify-content:center}#paletteLaunch .searchtext,#paletteLaunch kbd{display:none}#paletteLaunch .searchglyph{font-size:17px}}
@media(max-width:1060px){:root{--rw:322px;--th:294px}}
@media(max-width:900px){#workspace #tab_media,#workspace #tab_lyrics,#workspace [id^="rtab_"].tabbody{top:96px}body.focus-editor #workspace{grid-template-columns:minmax(0,1fr)!important}}
@media(max-width:650px){:root{--nw:58px;--th:254px;--top:52px}#topbar{padding:0 7px;gap:6px}#paletteLaunch{min-width:30px;width:30px}#player{padding:10px 9px}#focusPreview .focus-label{display:none}#focusPreview{padding:6px 8px}#empty h3{font-size:17px}#empty p{font-size:10px}.centerbar{height:48px;min-height:48px;padding:0 11px}.previewbadge{display:none}#ctrl{padding:6px 7px;gap:4px}#tlbar{padding:6px}#commandPalette{padding-top:62px}}
@media(max-height:740px){:root{--th:248px}#empty .emptyicon{width:52px;height:52px}#empty{gap:7px}}
@media(prefers-reduced-motion:reduce){#commandPalette{backdrop-filter:none}}

@keyframes panelEnter{from{opacity:0;transform:translateY(4px)}to{opacity:1;transform:translateY(0)}}
.tabbody:not([hidden]),.tlmenu[open]>.grp,#workspaceMenu[open] .workspace-menu-pop,#mmenu:not([hidden]),#toast:not([hidden]),#commandPalette:not([hidden]) .command-sheet,.pjmask:not([hidden]) .pjbox,#exportReview[open]{animation:panelEnter .18s ease-out}
button:not(.wc):active:not(:disabled){transform:translateY(1px)}
.ui-icon,.command-ico,.brand b,#paletteLaunch .searchglyph{color:#b09ac8}
#commandPalette{backdrop-filter:none}
body{isolation:isolate}
#vizbg{position:fixed;inset:0;width:100vw;height:100vh;z-index:-1;pointer-events:none;opacity:.3}
body.bgviz #workspace,body.bgviz #player,body.bgviz #paneL{background:transparent}
body.bgviz #paneC{background:rgba(11,13,19,.62)}
body.bgviz #paneT,body.bgviz #ltabs,body.bgviz #rtabs{background:rgba(16,18,26,.82)}
body.bgviz #tlscroll{background:rgba(12,15,21,.74)}
body.bgviz #workspace #tab_media,body.bgviz #workspace #tab_lyrics,body.bgviz #workspace [id^="rtab_"].tabbody{background:rgba(17,20,27,.83)}
button:active:not(:disabled){translate:0 1px}
#exportReview{width:min(960px,94vw);max-height:94vh;padding:16px;background:#151a24;color:#edf0f8;border:1px solid #343d4d;border-radius:12px}
#exportReview::backdrop{background:#070a10cc}
#exportReview h2{margin:0 0 10px}
#exportReviewVideo{display:block;width:100%;max-height:72vh;background:#000}
#exportReview .row{gap:10px;margin-top:12px}
#exportReviewSave{padding:8px 12px;border-radius:6px}
/* Timeline workspace */
#paneT{--track-label:112px;--timeline-cursor:#f4c876;overflow:visible;background:#10141c}
.tlheading{height:40px;gap:14px;padding:0 13px;background:#161b25}
.tlheading h2{font-size:13px;margin:0;color:#edf0f8}
.tlheading #tlnote{display:block;padding:0;color:#9ba7b8;font-size:11px}
#tlPosition{flex:none;font:600 12px/1 Consolas,monospace;color:var(--timeline-cursor);white-space:nowrap}
#tlPosition small{font:inherit;color:#a2adbe}
.historytools button{min-height:26px;color:#c1cad9;font-size:10px}
#tlbar{min-height:0;max-height:none;padding:6px 12px;gap:5px;overflow:visible;background:#111620}
#tlbar button.tiny,#tlbar .tlmenu>summary{min-height:29px;font-size:11px}
#tlbar .mainactions{margin:0;padding-right:6px}
#tlbar .tlviewtools{margin-left:auto}
#tlbar .clip-space-control{display:flex;align-items:center;gap:5px;color:#9da7b7;font-size:9px}
#tlbar .clip-space-control input{width:70px;min-width:54px;padding:0}
#tlbar .clip-space-control output{min-width:34px;color:#c7d0df;text-align:right;font-size:9px}
#tlbar .zoomtools{margin-left:0;padding-left:6px}
#tlbar .zoomtools button{font-size:11px}
#tlbar .tool-toggle[aria-pressed=true]{background:#2c2949;border-color:#5c5188;color:#e0d8ff}
#tlbar .tlmenu>summary{color:#c7d0df}
#tlbar .tlmenu>.grp{top:auto;bottom:calc(100% + 6px);max-height:min(390px,52vh);overflow:auto}
#tlbar .track-menu>.grp{min-width:228px;max-width:min(310px,calc(100vw - 75px));padding:8px}
#trkbar{display:grid;gap:3px;padding:0;background:transparent;border:0}
#trkbar .tkc{padding:3px 4px 3px 8px;background:#171d28}
#trkbar .tn{margin-right:auto;text-align:left;color:#c7d0df}
#trkbar .tkc button{width:23px;min-width:23px;min-height:23px;height:23px;padding:0;text-align:center;flex:none}
#tlLegend{padding:7px 0 0;border:0;background:transparent;color:#adb9cb}
#tlNavigator{display:flex;align-items:center;flex:none;height:28px;background:#111620;border-bottom:1px solid #2a3342}
.overview-title{width:var(--track-label);padding-left:13px;color:#9ba8ba;font-size:10px;font-weight:600;flex:none}
#tlOverview{--view-start:0%;--view-width:100%;--overview-time:0%;position:relative;flex:1;height:16px;margin-right:9px;overflow:hidden;border:1px solid #344053;border-radius:4px;background:#090d14;cursor:crosshair;touch-action:none}
#tlOverview[aria-disabled=true]{opacity:.55;cursor:default}
#overviewClips,#overviewViewport,#overviewPlayhead{position:absolute;inset:0;pointer-events:none}
#overviewClips span{position:absolute;top:3px;bottom:3px;border-radius:1px;background:rgba(var(--vc,102,151,222),.8)}
#overviewClips .del{background:#a44b60}
#overviewViewport{left:var(--view-start);right:auto;width:var(--view-width);border:1px solid #9baaca;background:#9baaca26;border-radius:3px}
#overviewPlayhead{left:var(--overview-time);right:auto;width:2px;background:var(--timeline-cursor);transform:translateX(-1px)}
#tlscroll{padding:0;background:#0d121b;overscroll-behavior:contain;scrollbar-gutter:stable}
#tl{width:calc(var(--track-label) + (100% - var(--track-label)) * var(--tlz,1));min-width:100%;min-height:100%;padding:0;border:0;border-radius:0;overflow:visible;background:transparent;touch-action:auto}
.tlrow{min-height:0;border-bottom:1px solid #242e3d}
.tlrow:last-child{border-bottom:1px solid #242e3d}
.tlrow .tlname{left:0;z-index:8;width:var(--track-label);justify-content:flex-start;min-width:0;margin:0;padding:7px 11px 7px 13px;border:0;border-right:1px solid #344052;border-radius:0;background:#171f2c;color:#d9e1ee!important;font-size:11px;text-transform:none;letter-spacing:.01em}
.tlname .track-title{display:block;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.trk .tlrow .tlname{background:#171f2c;box-shadow:inset 3px 0 var(--track-color,#9eb3cf)}
.trk[data-trk=video]{--track-color:#80adff}
.trk[data-trk=audio]{--track-color:#68d7ce}
.trk[data-trk=text]{--track-color:#bea6fe}
.trk[data-trk=image]{--track-color:#e1a6dc}
.trk[data-trk=adjust]{--track-color:#a7c8ef}
#rowSlow{--track-color:#e5ae70}
.trk.off .tlrow .tlname{opacity:1;color:#818d9e!important}
.trk.locked .tlrow .tlname .track-title::after{content:" · Locked";font-size:9px;color:#a6b2c3}
#tlRuler{position:sticky;top:0;z-index:9;background:#1a2230}
#tlRuler .tlname{background:#1a2230;color:#aebacf!important}
#tl .lane{margin:0;border:0;border-radius:0;box-shadow:none;background-color:#101722;background-image:linear-gradient(to right,#8fa4c221 1px,transparent 1px),linear-gradient(to right,#8fa4c211 1px,transparent 1px);background-size:var(--major-grid,0) 100%,var(--minor-grid,0) 100%;touch-action:none}
#tl .trk.off .lane{opacity:.5}
#tl .trk.locked .lane{background-color:#1e2330}
#tl #laneR{height:28px;background-color:#1a2230}
.tick{padding:4px 0 0 5px;border:0;color:#b3bfd0;font:500 10px/1.25 Consolas,monospace}
.tick::after{content:"";position:absolute;left:0;bottom:0;height:5px;border-left:1px solid #71839d}
.tl-marker{position:absolute;left:calc(var(--track-label) + (100% - var(--track-label)) * var(--at,0));top:0;bottom:0;width:1px;pointer-events:none;z-index:7}
#ph{display:block;margin-left:0;width:1px;background:var(--timeline-cursor);box-shadow:none}
#ph::before{content:none}
#rulerHead{position:absolute;top:0;bottom:0;left:calc(100% * var(--at,0));width:1px;background:var(--timeline-cursor);pointer-events:none}
#hlMarkers{position:absolute;inset:0;pointer-events:none}
#laneR .hl-marker{position:absolute;bottom:0;min-height:0;width:12px;height:10px;padding:0;border:0;
  border-radius:2px;transform:translateX(-50%);background:#ffd288;box-shadow:none;pointer-events:auto}
#laneR .hl-marker.discarded{background:#8792a5}
#hlResults .row{justify-content:space-between;align-items:center;margin:3px 0}
#rulerHead::before{content:"";position:absolute;left:-5px;top:0;width:11px;height:9px;background:var(--timeline-cursor);clip-path:polygon(0 0,100% 0,100% 55%,50% 100%,0 55%)}
#snapGuide{background:#74e4e3;box-shadow:0 0 0 1px #74e4e327}
#laneV{height:132px}
#laneL{height:40px}
#tl .bar,#tl .vbar{min-width:1px;border-radius:4px;padding-inline:9px;text-shadow:0 1px 3px #070912;transition:none}
#tl .bar .h,#tl .vbar .h{width:min(8px,24%);min-width:0;border-radius:0;background:#ffffff2c}
#tl .bar .h:hover,#tl .vbar .h:hover{background:#ffffff82}
#tl .bar .clip-label,#tl .vbar .vt{position:relative;display:block;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;pointer-events:none}
#tl .bar .clip-label,#tl .vbar .vt{font-size:11px;font-weight:650}
#tl .vbar .vt,#tl .mus .clip-label{font-size:13px;line-height:16px}
#tl .bar.ln .clip-label{font-size:inherit}
#tl .vbar.cur{box-shadow:inset 0 -2px var(--timeline-cursor)}
#tl .bar.sel,#tl .vbar.sel{z-index:3}
#tl .wave{top:22px;height:calc(100% - 22px);opacity:.9}
.filmstrip{position:absolute;inset:0;display:flex;pointer-events:none;opacity:.66}
.filmstrip span{flex:1;min-width:0;background-image:var(--film-url);background-size:1200% 100%;background-repeat:no-repeat}
#tl .vbar .wave{top:16%;bottom:auto;height:68%;fill:#c1cbd8;opacity:.65;background:linear-gradient(transparent,#080d16ba 26% 74%,transparent)}
#tl .vbar .vt{z-index:2;width:max-content;max-width:100%;background:#10141ce6;padding:0 4px;border-radius:3px}
#tl .vbar.sel{outline-color:#b29acb}
#tl .vbar.sel .h{background:#b29acb}
#tl .vbar.sel .h::after{content:"";position:absolute;top:50%;left:50%;width:2px;height:11px;background:#171b23;transform:translate(-50%,-50%)}
#tl .vvoid{border-radius:4px;color:#aab5c6}
.timeline-empty{display:flex;align-items:center;gap:10px;height:100%;padding:4px 12px;color:#9ba8bc;font-size:11px}
.timeline-empty button{min-height:27px;padding:4px 9px;font-size:11px}
@media(max-width:1280px){#ltabs .railfoot button{font-size:0}}
@media(max-width:1060px){#workspaceMenu>summary .view-label{display:none}}
@media(max-width:900px){
  #rtabs,#workspace #tab_media,#workspace #tab_lyrics,#workspace [id^="rtab_"].tabbody{bottom:var(--th)}
  #tlbar #tlz{display:none}
}
@media(max-width:750px){#paneT{--track-label:88px}.tlheading{gap:8px;padding:0 8px}#tlbar{padding:5px 7px}.tlrow .tlname,.overview-title{padding-left:9px}}
@media(max-width:650px){#paneT{--track-label:74px}#tlbar .tlmenu>.grp{position:fixed;left:64px;right:auto;top:auto;bottom:10px;max-height:calc(100vh - 20px);min-width:min(218px,calc(100vw - 72px));max-width:calc(100vw - 72px);overflow:auto}#tlbar .tlmenu.track-menu>.grp{left:auto;right:8px}#tlbar .tlviewtools{margin-left:0}.tlheading #tlnote{display:none}.historytools button{padding-inline:5px}.timeline-empty span{display:none}}
@media(max-height:760px) and (min-width:651px){:root{--th:270px}}


/* ========================================================================
   1.6.12 — VIOLET WORKSPACE / COMPACT AUDIO / UNIFIED WAVEFORMS
   ======================================================================== */
:root{
 --acc:#8068f8;--acc2:#b39fff;--accd:#6e57e6;
 --soft:rgba(128,104,248,.17);--soft2:rgba(128,104,248,.085);
 --t-text:#997cf4;--t-text-rgb:153,124,244;
}
body{background:linear-gradient(160deg,#080a13 0%,#0b0a15 65%,#090c16 100%)}
#topbar{background:linear-gradient(90deg,#11101c,#0d101a 70%,#10101a)}
#goExport,#tab_media .sect:first-child #vidBtn{
 color:#f4efff;background:linear-gradient(120deg,#6c51d9,#7559e6);border:1px solid #927bf3;
 box-shadow:inset 0 1px rgba(255,255,255,.12),0 3px 15px rgba(75,50,169,.2)
}
#goExport:hover:not(:disabled),#tab_media .sect:first-child #vidBtn:hover:not(:disabled){
 background:linear-gradient(120deg,#8067ed,#9179fb);border-color:#b3a5ff;color:white;
 box-shadow:0 6px 20px rgba(89,61,198,.27)
}
.brand b,.ui-icon,.command-ico,#paletteLaunch .searchglyph{color:#b3a1ff}
#ltabs{
 background:linear-gradient(155deg,#121222 0%,#0d101c 48%,#100f1d 100%)!important;
 border-right:1px solid #29233e;padding:11px 10px 14px;gap:3px
}
.railbrand{display:flex;align-items:center;gap:9px;min-height:44px;margin-bottom:11px;padding:7px 8px 11px;border-bottom:1px solid #2a2640;color:#c4b5fd}
.railbrand-mark{display:grid;place-items:center;flex:none;width:27px;height:27px;border:1px solid #55438a;border-radius:9px;background:linear-gradient(140deg,#37265f,#17152e);font-size:15px;box-shadow:0 0 18px rgba(125,89,248,.16)}
.railbrand-copy{display:flex;flex-direction:column;gap:0;color:#ded6ff;font-size:9px;font-weight:800;letter-spacing:.13em}
.railbrand-copy small{color:#706984;font-size:7px;font-weight:650;letter-spacing:.11em}
.railbrand-dot{width:5px;height:5px;border-radius:50%;margin-left:auto;background:#8c75e8;box-shadow:0 0 9px #7158d0}
#ltabs .navlabel{display:flex;align-items:center;gap:9px;margin:12px 8px 6px;color:#8a81a3;font-size:8px;letter-spacing:.13em}
#ltabs .navlabel::after{content:"";height:1px;flex:1;background:linear-gradient(90deg,#40365f,transparent)}
#ltabs button:not(.sec){position:relative;overflow:hidden;isolation:isolate;min-height:45px;border-radius:10px;padding:7px 8px;color:#9f9bb0;transition:background .17s ease,border-color .17s ease,color .17s ease,box-shadow .17s ease}
#ltabs button:not(.sec)::after{content:"";position:absolute;inset:0;border-radius:inherit;pointer-events:none;opacity:0;z-index:0;background:linear-gradient(90deg,rgba(255,255,255,.025) 0%,rgba(167,139,250,.12) 24%,rgba(124,90,235,.09) 49%,rgba(255,255,255,.025) 100%);background-size:300px 100%;background-repeat:repeat-x;transition:opacity .22s ease;animation:navFlow 15s linear infinite}
#ltabs button:not(.sec)>*{position:relative;z-index:1}
#ltabs button:not(.sec):hover:not(:disabled){background:rgba(127,99,232,.08);border-color:rgba(145,121,246,.14);color:#f2edff;box-shadow:inset 0 1px rgba(255,255,255,.03),0 6px 16px rgba(33,21,65,.10)}
#ltabs button:not(.sec):hover:not(:disabled)::after{opacity:.72}
#ltabs button.on:not(.sec){background:linear-gradient(105deg,rgba(112,77,229,.16),rgba(75,61,127,.08));border-color:rgba(149,119,255,.24);color:#fff;box-shadow:inset 0 1px rgba(255,255,255,.05),0 4px 18px rgba(33,21,65,.12)}
#ltabs button.on:not(.sec)::after{opacity:.82}
#ltabs button.on::before{left:-11px;top:8px;bottom:8px;width:3px;background:#a78bfa;box-shadow:0 0 10px rgba(167,139,250,.42)}
#ltabs .navicon{background:linear-gradient(145deg,#1e1b32,#161724);border:1px solid #2d2844;color:#9b92b9;transition:transform .18s,border-color .18s,background .18s,box-shadow .18s}
#ltabs button.on .navicon{background:linear-gradient(140deg,#4c3a8f,#2f244f);border-color:#6754a5;color:#eee7ff;box-shadow:0 2px 10px rgba(103,73,204,.12)}
#ltabs button:hover .navicon{background:#2c2345;border-color:#574581;color:#d8cfff;transform:translateY(-1px)}
@keyframes navFlow{from{background-position:0px 0}to{background-position:-300px 0}}
/* Hover-only stream of small cubes behind left rail button content.
   No animation is active on a selected button or once the cursor leaves. */
#ltabs button[data-t] .nav-cube-trail{
 position:absolute!important;inset:0!important;overflow:hidden;display:block;
 z-index:0!important;border-radius:inherit;pointer-events:none;
 opacity:0;transition:opacity .13s ease
}
#ltabs button[data-t]:hover:not(.on):not(:disabled) .nav-cube-trail{opacity:1}
#ltabs button[data-t] .nav-cube-trail i{
 position:absolute;display:block;left:calc(100% + 12px);top:var(--cube-y);
 width:var(--cube-size);height:var(--cube-size);border-radius:1px;
 border:1px solid rgba(207,197,255,.52);
 background:linear-gradient(135deg,rgba(223,214,255,.34),rgba(120,102,214,.15));
 box-shadow:0 0 7px rgba(155,132,240,.17);
 opacity:0;transform:translate3d(0,0,0) rotate(45deg);
 animation:none
}
#ltabs button[data-t]:hover:not(.on):not(:disabled) .nav-cube-trail i{
 animation:navCubeStream var(--cube-speed) linear infinite;
 animation-delay:var(--cube-delay)
}
@keyframes navCubeStream{
 0%{transform:translate3d(0,0,0) rotate(30deg);opacity:0}
 15%{opacity:var(--cube-opacity)}
 70%{opacity:calc(var(--cube-opacity) * .8)}
 100%{transform:translate3d(-285px,var(--cube-dy),0) rotate(-155deg);opacity:0}
}
@media(prefers-reduced-motion:reduce){
 #ltabs button[data-t] .nav-cube-trail{display:none!important}
}
#ltabs .navcopy b{font-size:11px;letter-spacing:.005em}
#ltabs .navcopy small{color:#78728c;font-size:8.5px}
#ltabs button.on .navcopy small{color:#a99cce}
#ltabs .navstep{background:#211c33;color:#978cb8}
#ltabs button.on .navstep{color:#f8f5ff;background:#664cc0}
.railfoot{margin-top:11px;border-top:1px solid #29243c;padding-top:10px}
.railfootTitle{color:#867ca0}
#ltabs .railfoot button{color:#a7a0bd}
#ltabs .railfoot button:hover{border-color:#403460;color:#eee8ff}
.railtip{color:#85799c}
/* v1.6.15 - small, capped background spectrum through soft glass panels */
body{isolation:isolate;background:#080910}
#workspace{position:relative;z-index:1}
#vizbg{position:fixed;inset:0;width:100vw;height:100vh;display:block;opacity:.90;pointer-events:none;z-index:0}
#vizbg[hidden]{display:none!important}
body.bgviz #workspace,body.bgviz #paneL{background:transparent}
body.bgviz #paneC{background:rgba(12,13,23,.60)}
body.bgviz #player{background:linear-gradient(120deg,rgba(12,13,22,.65),rgba(17,16,30,.54))}
body.bgviz #paneT{background:rgba(16,19,29,.78)}
body.bgviz #ltabs{background:linear-gradient(155deg,rgba(17,16,28,.78),rgba(10,13,23,.70),rgba(13,11,25,.76))!important}
body.bgviz #rtabs{background:rgba(17,19,28,.77)}
body.bgviz #tlscroll{background:rgba(12,17,27,.72)}
body.bgviz #workspace #tab_media,body.bgviz #workspace #tab_lyrics,body.bgviz #workspace [id^="rtab_"].tabbody{background:rgba(15,18,27,.74)}
body.bgviz #ltabs,body.bgviz #rtabs,body.bgviz #workspace #tab_media,body.bgviz #workspace #tab_lyrics,body.bgviz #workspace [id^="rtab_"].tabbody{
 backdrop-filter:blur(8px) saturate(112%);-webkit-backdrop-filter:blur(8px) saturate(112%);
 border-color:rgba(173,154,230,.12)
}
body.bgviz #paneC,body.bgviz #paneT{border-color:rgba(173,154,230,.12)}
/* Animated Sl-Envy app brand. Real moving gradient layer above the card background. */
#topbar .brand{
 position:relative;isolation:isolate;overflow:hidden;
 display:flex;align-items:center;gap:9px;
 width:calc(var(--nw) - 5px);min-width:174px;flex:0 0 auto;
 padding:7px 11px 7px 9px;
 border:1px solid rgba(153,128,224,.32);border-radius:16px;
 background:#171224;
 box-shadow:inset 0 1px rgba(255,255,255,.06),0 8px 24px rgba(35,20,65,.25);
}
#topbar .brand::before{
 content:"";position:absolute;inset:0;z-index:0;pointer-events:none;
 border-radius:inherit;
 background:linear-gradient(90deg,#241b3d 0%,#49366e 19%,#7761a6 38%,#46336d 58%,#302446 79%,#241b3d 100%);
 background-size:380px 100%;background-repeat:repeat-x;
 animation:brandPaletteDrift 16s linear infinite;
}
#topbar .brand::after{
 content:"";position:absolute;inset:0;z-index:1;pointer-events:none;border-radius:inherit;
 background:linear-gradient(90deg,transparent 0%,rgba(233,221,255,.045) 22%,rgba(237,227,255,.14) 41%,rgba(203,185,255,.085) 54%,transparent 76%,transparent 100%);
 background-size:460px 100%;background-repeat:repeat-x;
 animation:brandGlassSweep 19s linear infinite;
 mix-blend-mode:screen;
}
#topbar .brand>*{position:relative;z-index:2}
#topbar .brand #logo{width:30px;height:30px;flex:none;border:1px solid rgba(210,196,249,.29);box-shadow:0 0 0 1px rgba(22,14,36,.35),0 0 12px rgba(179,150,255,.23);animation:brandIconPulse 6s ease-in-out infinite}
#topbar .brand span:not(.brand-cubes){color:#f3efff;text-shadow:0 1px 8px rgba(12,8,25,.8)}
#topbar .brand b{color:#f4efff;animation:brandNameGlow 7s ease-in-out infinite}
.brand-cubes{display:flex;align-items:center;justify-content:center;gap:4px;width:28px;height:28px;flex:none;margin-left:auto;pointer-events:none}
.brand-cubes i{width:7px;height:7px;display:block;flex:none;border:1px solid rgba(228,212,255,.62);background:rgba(214,194,255,.15);transform:rotate(43deg);box-shadow:0 0 7px rgba(190,163,255,.18);animation:brandCubeFloat 8s ease-in-out infinite}
.brand-cubes i:nth-child(2){width:5px;height:5px;animation-delay:-2.6s}
.brand-cubes i:nth-child(3){width:4px;height:4px;animation-delay:-5.2s}
/* Every loop ends on the identical pixel pattern it started with. */
@keyframes brandPaletteDrift{from{background-position:0px 0}to{background-position:-380px 0}}
@keyframes brandGlassSweep{from{background-position:0px 0}to{background-position:-460px 0}}
@keyframes brandIconPulse{0%,100%{box-shadow:0 0 0 1px rgba(22,14,36,.35),0 0 9px rgba(165,142,239,.16)}50%{box-shadow:0 0 0 1px rgba(22,14,36,.35),0 0 18px rgba(210,185,255,.40)}}
@keyframes brandNameGlow{0%,100%{color:#d5c9f5}50%{color:#fff}}
@keyframes brandCubeFloat{0%,100%{transform:translateY(3px) rotate(42deg);opacity:.36}50%{transform:translateY(-3px) rotate(74deg);opacity:1}}
@media(max-width:720px){#topbar .brand{min-width:146px;width:146px;padding:6px 8px;gap:6px}.brand-cubes{display:none}}
@media(prefers-reduced-motion:reduce){#topbar .brand::before,#topbar .brand::after,#topbar .brand #logo,#topbar .brand b,.brand-cubes i{animation:none!important}}
/* Unified waveform in video and audio clips, with played-region highlighting. */
#tl .bar.mus,#tl .vbar{isolation:isolate}
#tl .bar.mus .wave,#tl .vbar .wave{
 position:absolute;inset:0;width:100%;height:100%;top:0;bottom:auto;
 fill:#b8b0ff;opacity:.44;background:none;pointer-events:none;z-index:1
}
#tl .vbar .wave{fill:#b8b0ff;opacity:.44}
#tl .bar.mus .wave{fill:#b8b0ff;opacity:.44}
#tl .bar.mus .wave.played,#tl .vbar .wave.played{
 opacity:.94;fill:#e8dfff;clip-path:inset(0 calc(100% - var(--wave-progress,0%)) 0 0)
}
#tl .bar.mus .clip-label,#tl .vbar .vt{
 position:absolute;z-index:3;left:10px;top:6px;right:auto;display:block;
 max-width:calc(100% - 20px);width:max-content;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;
 padding:2px 6px;border:1px solid rgba(198,183,255,.18);border-radius:4px;
 background:rgba(15,13,29,.72);color:#f0ebff;font-size:9px!important;
 line-height:12px!important;font-weight:650!important;letter-spacing:0;text-shadow:none;
 pointer-events:none
}
#tl .vbar .filmstrip{opacity:.28}
#tl .bar.mus{background:rgba(86,71,153,.45)!important;border-color:#7561be!important}
#tl .bar.mus:hover{background:rgba(99,78,177,.5)!important}
#tl .bar.mus.sel{outline-color:#b6a4ff}
#tl .vbar{background:rgba(75,61,145,.40);border-color:rgba(139,121,223,.7)}
#tl .vbar.sel{outline-color:#b6a4ff}
.tlrow .tlname{font-size:10px;letter-spacing:0}
/* Empty preview: solid black with the foreground nanobot swarm.
   Reserve a dedicated canvas row so the graphic never overlaps the caption. */
#empty{position:absolute;inset:0;display:grid;grid-template-rows:minmax(0,1fr) auto minmax(0,.17fr);
 align-items:stretch;justify-items:center;gap:0;overflow:hidden;padding:10px 14px 12px;
 pointer-events:auto;cursor:pointer;container-type:size;
 background:#000;
 border:0;border-radius:inherit;touch-action:manipulation}
#empty[hidden]{display:none!important}
#empty:focus-visible{outline:2px solid #9d8ce6;outline-offset:-3px}
#empty .nanobot-slot{position:relative;min-width:0;min-height:0;width:100%;height:100%;overflow:hidden;pointer-events:none;
 background:#000}
/* The particle layer covers the entire empty preview, not just the orb's grid row.
   Escaping nanobots can therefore float outside the sphere without a square clipping edge. */
#empty #nanobotSphere{position:absolute;inset:0;display:block;width:100%;height:100%;pointer-events:none;z-index:1}
#empty .nanobot-slot{grid-row:1}
#empty::after{content:"";grid-row:3;display:block;pointer-events:none;min-height:0}
#empty .emptymeta{grid-row:2;position:relative;inset:auto;left:auto;bottom:auto;transform:none;
 display:flex;flex-direction:column;align-items:center;justify-content:center;gap:5px;
 width:100%;max-width:560px;padding:0 10px;margin:0 auto;text-align:center;pointer-events:none;z-index:2}
#empty .emptymeta h3{margin:0;color:#f7f7ff;font-size:clamp(15px,1.45vw,20px);font-weight:760;letter-spacing:-.045em;line-height:1.12}
#empty .emptymeta p{margin:0;color:#d3d7e2;font-size:clamp(10px,1vw,13px);line-height:1.42}
#empty .emptymeta small{display:block;color:#959eb1;font-size:clamp(8px,.8vw,10.5px);line-height:1.4;letter-spacing:.02em}
#empty button[hidden]{display:none!important}
@container (max-height:300px){#empty .emptymeta{gap:4px}#empty .emptymeta h3{font-size:16px}#empty .emptymeta p{font-size:11px}#empty .emptymeta small{font-size:9px}}
@container (max-height:220px){#empty .emptymeta{gap:2px}#empty .emptymeta h3{font-size:13px}#empty .emptymeta p{font-size:10px}#empty .emptymeta small{display:none}}
@media(max-width:650px){#empty{padding:7px 10px 10px}#empty .emptymeta{padding:0 4px}}
@media(prefers-reduced-motion:reduce){#empty{background:#000}}
/* Boot terminal IS the startup animation: neutral black/white, restrained violet. */
#bootScreen{position:fixed;inset:0;z-index:2147483640;display:flex;align-items:center;justify-content:center;padding:20px;pointer-events:none;background:transparent;opacity:1;transition:opacity .38s ease,visibility .38s ease}
#bootScreen.boot-done{opacity:0;visibility:hidden}
.boot-terminal{width:min(670px,92vw);min-height:340px;max-height:78vh;border:1px solid #393b45;border-radius:11px;overflow:hidden;background:#08090d;box-shadow:0 24px 70px rgba(0,0,0,.7),0 0 0 1px rgba(205,194,255,.055),0 0 25px rgba(113,91,166,.09);font:12px/1.65 Consolas,'Cascadia Code',monospace;color:#c9cbd3;animation:bootTerminalIn .42s cubic-bezier(.2,.7,.2,1) both}
.boot-top{display:flex;align-items:center;gap:11px;padding:13px 17px;border-bottom:1px solid #292b34;color:#e8e9ef;font-size:10px;font-weight:700;letter-spacing:.1em;background:#101116}
.boot-sigil{display:grid;place-items:center;background:#17171f;border:1px solid #3b3548;color:#beb4da;border-radius:5px;width:24px;height:24px;font-size:13px}
.boot-version{margin-left:auto;color:#91939e;font-weight:450;font-size:10px}
.boot-mid{padding:19px 22px 23px;min-height:300px;display:flex;flex-direction:column;background:linear-gradient(180deg,#090a0e,#07080c)}
.boot-code-label{color:#f3f3f6;font-size:11px;font-weight:700;letter-spacing:.08em;margin-bottom:16px}
.boot-cursor{color:#a397c5;animation:bootCursor .42s steps(1) infinite}
.boot-lines{display:flex;flex-direction:column;gap:5px;min-height:190px;white-space:pre-wrap;font-size:11px}
.boot-line{color:#a9aab5;animation:bootLine .11s ease-out}
.boot-line::before{content:'>';color:#807294;margin-right:10px}
.boot-line.good{color:#f1f1f5}
.boot-bottom{display:flex;align-items:center;gap:12px;padding:10px 17px;border-top:1px solid #292b34;color:#7f818b;font-size:9px;letter-spacing:.06em;background:#101116}
.boot-progress{display:block;flex:1;height:2px;background:#2a2b34;overflow:hidden}
.boot-progress span{display:block;width:0;height:100%;background:linear-gradient(90deg,#8b829e,#b6b0c7);animation:bootLoad 3.05s ease-out forwards}
@keyframes bootTerminalIn{from{opacity:0;transform:translateY(10px) scale(.985)}to{opacity:1;transform:translateY(0) scale(1)}}
@keyframes bootLine{from{opacity:0;transform:translateX(-6px)}to{opacity:1;transform:translateX(0)}}
@keyframes bootCursor{50%{opacity:0}}
@keyframes bootLoad{to{width:100%}}
@media(max-width:1280px){.railbrand{padding-left:4px;padding-right:4px}}
@media(max-width:650px){.railbrand{justify-content:center}.railbrand-copy,.railbrand-dot{display:none!important}}
@media(max-height:700px){#vizbg{height:100vh}}
@media(prefers-reduced-motion:reduce){.boot-progress span,.boot-cursor,.boot-terminal{animation:none!important}#bootScreen{transition:none}}


/* v1.6.27 timeline polish */
#tlbar{
  padding:10px 12px;
  gap:8px;
  background:linear-gradient(180deg,rgba(17,22,32,.96),rgba(13,18,28,.94));
  border-top:1px solid rgba(255,255,255,.03);
  border-bottom:1px solid rgba(72,83,108,.44);
  box-shadow:inset 0 1px rgba(255,255,255,.03);
}
#tlbar>.grp{gap:6px}
#tlbar .mainactions{margin:0;padding-right:10px;border-right:1px solid rgba(65,75,98,.42)}
#tlbar .mainactions #tlSplit{
  background:linear-gradient(180deg,rgba(144,118,255,.18),rgba(103,83,191,.12));
  border-color:rgba(155,131,255,.30);
  color:#dbd2ff;
  box-shadow:inset 0 1px rgba(255,255,255,.06);
}
#tlbar button.tiny,#tlbar .tlmenu>summary{
  min-height:34px;
  padding:7px 12px;
  font-size:11px;
  font-weight:650;
  border-radius:10px;
}
#tlbar button.tiny{
  background:linear-gradient(180deg,#151b27,#101520);
  border:1px solid #2d3444;
  color:#cdd5e4;
  box-shadow:inset 0 1px rgba(255,255,255,.025);
}
#tlbar button.tiny:hover:not(:disabled){
  background:linear-gradient(180deg,#1c2433,#151c28);
  border-color:#46526a;
  color:#f5f7fd;
  transform:translateY(-1px);
  box-shadow:0 10px 24px rgba(0,0,0,.18),inset 0 1px rgba(255,255,255,.03);
}
#tlbar button.tiny:disabled{opacity:.48}
#tlbar .tlmenu{position:relative;isolation:isolate}
#tlbar .tlmenu>summary{
  gap:8px;
  background:linear-gradient(180deg,#171d2a,#111722);
  border:1px solid #323b4c;
  color:#d4dbeb;
  box-shadow:inset 0 1px rgba(255,255,255,.03);
}
#tlbar .tlmenu>summary:hover{
  background:linear-gradient(180deg,#1d2433,#151c29);
  border-color:#4a5670;
  color:#ffffff;
}
#tlbar .tlmenu[open]>summary{
  background:linear-gradient(180deg,rgba(128,104,229,.20),rgba(69,56,128,.12));
  border-color:rgba(157,136,255,.32);
  color:#f2edff;
  box-shadow:0 8px 22px rgba(39,24,84,.18),inset 0 1px rgba(255,255,255,.06);
}
#tlbar .tlmenu>summary>span{color:#857caa;font-size:11px}
#tlbar .tlmenu[open]>summary>span{color:#c6bbff}
#tlbar .tlmenu>.grp{
  gap:8px;
  min-width:240px;
  padding:12px;
  background:linear-gradient(180deg,rgba(19,24,35,.98),rgba(14,19,28,.98));
  border:1px solid #384355;
  border-radius:14px;
  box-shadow:0 24px 56px rgba(0,0,0,.42),0 0 0 1px rgba(255,255,255,.02) inset;
  backdrop-filter:blur(16px) saturate(115%);
  -webkit-backdrop-filter:blur(16px) saturate(115%);
}
#tlbar .tlmenu>.grp .gl{
  padding:0 2px 1px;
  color:#8f9cb0;
  font-size:8px;
  font-weight:800;
  letter-spacing:.14em;
  text-transform:uppercase;
}
#tlbar .tlmenu>.grp button{
  min-height:36px;
  padding:8px 11px;
  border-radius:10px;
  background:linear-gradient(180deg,#1a2130,#141b28);
  border:1px solid #2e3748;
  color:#d7deee;
  font-size:11px;
  font-weight:620;
}
#tlbar .tlmenu>.grp button:hover{
  background:linear-gradient(180deg,#232b3b,#1b2433);
  border-color:#4b5970;
  color:#fff;
  transform:translateY(-1px);
}
#tlbar .tlmenu .menusep{margin:3px 0;background:linear-gradient(90deg,transparent,#2b3443,transparent)}
#tlbar .tlmenu .menunote{color:#7f8a9b;font-size:9px;line-height:1.5}
#tlbar .tlmenu>.grp label{gap:5px;font-size:9.5px;color:#b3bdd0}
#tlbar .tlmenu>.grp label>span{justify-content:space-between;color:#cfd6e6}
#tlbar .tlmenu>.grp select,#tlbar .tlmenu>.grp input[type=number]{
  min-height:34px;
  border-radius:9px;
  background:#111723;
  border:1px solid #2d3646;
  color:#edf1fa;
}
#tlbar .tool-toggle[aria-pressed=true]{
  background:linear-gradient(180deg,#332d56,#262040);
  border-color:#665ba0;
  color:#efe9ff;
}
#tlbar .zoomtools{padding-left:8px;border-left:1px solid rgba(65,75,98,.42)}
#tlbar .zoomtools button{min-width:30px}

/* =======================================================================
   SL-ENVY 1.6.33 — NEAR-BLACK UI / VIOLET FOR INTENTIONAL HIGHLIGHTS ONLY
   Earlier design layers are preserved so project/editor behavior is unchanged.
   ======================================================================= */
:root{
 --bg:#070709;--panel:#0d0d10;--panel2:#111114;
 --raised:#18181d;--field:#0b0b0e;
 --line:#26262e;--line2:#393941;
 --fg:#f0f0f5;--fg2:#c6c5cf;--mut:#92919d;--mut2:#686772;
 --acc:#8d70ed;--acc2:#b49df9;--accd:#6d56c3;
 --soft:rgba(141,112,237,.15);--soft2:rgba(141,112,237,.075);
 --t-video:#61577d;--t-music:#665879;--t-text:#7e68b1;
 --t-slow:#77707f;--t-adj:#615b74;
 --t-video-rgb:97,87,125;--t-music-rgb:102,88,121;
 --t-text-rgb:126,104,177;--t-slow-rgb:119,112,127;
 --t-adj-rgb:97,91,116;
}
html,body{background:#070709!important;color:var(--fg)}
body{background-image:none!important}
body::after{border-color:rgba(240,240,247,.26)}
*{scrollbar-color:#36363d transparent}
::-webkit-scrollbar-thumb{background:#34343a}
::-webkit-scrollbar-thumb:hover{background:#50505c}
/* Primary surfaces: no blue or violet tint on panels, glass and workspace. */
#workspace{background:#08080a!important}
#paneL,#paneR,#paneC,#paneT,.pane{background:#0c0c0f!important;border-color:#26262d!important}
#topbar{background:#0b0b0e!important;border-bottom:1px solid #292931!important}
#topbar::before{background:linear-gradient(90deg,transparent,rgba(165,151,221,.07),transparent)}
#ltabs{background:#0d0d10!important;border-right-color:#25252c!important}
#rtabs{background:#101013!important;border-color:#28282e!important}
#workspace #tab_media,#workspace #tab_lyrics,#workspace [id^="rtab_"].tabbody{
 background:#101013!important;border-color:#25252b!important
}
body.bgviz #paneL,body.bgviz #paneR,body.bgviz #paneC,body.bgviz #paneT{background:rgba(12,12,15,.87)!important}
body.bgviz #ltabs{background:rgba(13,13,16,.9)!important}
body.bgviz #rtabs{background:rgba(16,16,19,.9)!important}
body.bgviz #workspace #tab_media,body.bgviz #workspace #tab_lyrics,body.bgviz #workspace [id^="rtab_"].tabbody{
 background:rgba(16,16,19,.9)!important;border-color:#26262d!important
}
body.bgviz #player{background:#0b0b0d!important}
#paneC .centerbar,.centerbar{background:#101013!important;border-color:#27272e!important}
#player{background:#0b0b0d!important}
#stagewrap{background:#050506!important;border-color:#2b2b34!important}
#stage{border-color:#33333a!important}
#empty,#empty .nanobot-slot{background:#000!important}
#ctrl{background:#141417!important;border-color:#2d2d35!important}
.sbar{background:#151519!important;border-color:#2c2c33!important;color:#898892}
.previewbadge,.projectchip{background:#151519!important;border-color:#2b2b32!important;color:#b4b4c1}
#paletteLaunch,#workspaceMenu>summary,#focusPreview,.pshow{
 background:#16161a!important;border-color:#2e2e36!important;color:#bebdc7!important
}
#paletteLaunch:hover,#workspaceMenu>summary:hover,#focusPreview:hover,.pshow:hover{
 background:#212127!important;border-color:#555064!important;color:#f4f3f8!important
}
#paletteLaunch kbd,kbd{background:#1a1a1f!important;border-color:#35353e!important;color:#93939d!important}
/* Sl-Envy brand is the deliberate violet accent in an otherwise charcoal workspace.
   Do not override ::before background with !important: doing so freezes its
   animated background-position despite the keyframe timeline still running. */
#topbar .brand{
 background:#171026!important;
 border-color:rgba(177,145,255,.44)!important;
 box-shadow:inset 0 1px rgba(255,255,255,.085),0 0 0 1px rgba(138,96,228,.11),0 6px 19px rgba(53,29,99,.28)!important;
}
/* Inherit the purple repeating gradient, sizing and keyframes from the brand
   rules above. The repeat has matching endpoints for a seamless 16s drift. */
#topbar .brand::before{opacity:.98}
#topbar .brand::after{opacity:.77}
#topbar .brand #logo{
 background:#1b1329!important;
 border-color:rgba(206,175,255,.47)!important;
 box-shadow:0 0 10px rgba(176,134,255,.23);
}
#topbar .brand b{color:#eee7ff}
.brand-cubes i{
 border-color:rgba(226,208,255,.63);
 background:rgba(201,177,255,.19);
 box-shadow:0 0 7px rgba(193,155,255,.22);
}
/* Navigation: almost-black idle and selected cards; only active strip/icon is violet. */
.railbrand{color:#c6c4cf!important;border-color:#24242a!important}
.railbrand-mark{background:#1b1b20!important;border-color:#37343f!important;color:#d8cdeb!important;box-shadow:none!important}
.railbrand-copy{color:#d0ced9!important}
.railbrand-copy small,.railfootTitle,#ltabs .navlabel{color:#82818d!important}
#ltabs .navlabel::after{background:linear-gradient(90deg,#303038,transparent)!important}
#ltabs button[data-t]{background:#111115!important;border:1px solid transparent!important;color:#a8a6b2!important;box-shadow:none!important}
#ltabs button[data-t]:not(.on):hover{background:#1b1a20!important;border-color:#444052!important;color:#f2effa!important}
#ltabs button.on[data-t]{background:linear-gradient(110deg,#1d1b23,#17161c)!important;border-color:rgba(141,112,237,.43)!important;color:#f4f2fc!important;box-shadow:inset 2px 0 #8d70ed!important}
#ltabs button[data-t]::after{opacity:0!important}
#ltabs button[data-t]:hover:not(.on)::after{opacity:.38!important}
#ltabs button.on[data-t]::before{background:#9578f5!important;box-shadow:0 0 7px rgba(151,121,248,.3)!important}
#ltabs .navicon{background:#1c1c21!important;border-color:#33323b!important;color:#9693a4!important;box-shadow:none!important}
#ltabs button[data-t]:hover .navicon{background:#26232c!important;border-color:#4a435d!important;color:#dfd4fa!important}
#ltabs button.on .navicon{background:#352c4d!important;border-color:#655287!important;color:#e8dcff!important}
#ltabs .navstep{background:#222126!important;color:#85808f!important}
#ltabs button.on .navstep{background:#7358c9!important;color:#fff!important}
#ltabs .navcopy small{color:#807f89!important}
#ltabs button.on .navcopy small{color:#aba4c0!important}
.railfoot{border-color:#27272d!important}
#ltabs .railfoot button{color:#aaa8b5!important}
#ltabs .railfoot button:hover{color:#eee7ff!important;border-color:#61527c!important}
/* General cards, inputs, lists, and inspector components. */
.sect,.psec,.cue,.lytools,.pnote,.lyrbox,details.adv,#onlineLyrics,
#ptabs,.workspace-menu-pop,.modal,.pjbox,.command-sheet,
#libDrawer,#mmenu,.tlmenu>.grp{
 background-color:#141417!important;border-color:#2c2c33!important
}
#workspace .sect{background:transparent!important;border-color:#2a2a30!important}
.psec,.cue,.lytools,.pnote{background:#151518!important;border-color:#2e2e35!important}
.lytools .row,.cue,.psec .head{border-color:#2c2c32!important}
.cue:hover{background:#1b1b20!important;border-color:#46414e!important}
.cue.on{background:#211b2b!important;border-color:#7460a9!important}
#ptabs{background:#101013!important;border-color:#28282f!important}
#ptabs button{background:transparent!important;color:#93919e!important}
#ptabs button.on{background:rgba(141,112,237,.16)!important;border-color:rgba(141,112,237,.34)!important;color:#e5dafd!important}
select,input[type=text],input[type=number],textarea,input:not([type]),input[type=color],.cue textarea{
 background:#0e0e11!important;border-color:#33333b!important;color:#eeeef4!important
}
select:hover,input[type=text]:hover,input[type=number]:hover,textarea:hover{border-color:#4c4955!important}
select:focus,input[type=text]:focus,input[type=number]:focus,textarea:focus{border-color:#9c81ef!important;box-shadow:0 0 0 3px rgba(156,129,239,.11)!important}
option{background:#17171b!important;color:#ededf3}
label.chk,.psec label.chk{background:#111114!important;border-color:#303038!important}
label.chk:has(input:checked){border-color:rgba(141,112,237,.46)!important;background:rgba(141,112,237,.085)!important}
/* Regular buttons are graphite. Violet is reserved for priority controls. */
button,button.sec,button.tiny,.workspace-menu-pop button,
#tlbar button.tiny,#tlbar .tlmenu>summary,#tlbar .tlmenu>.grp button{
 background:#1a1a1f!important;border:1px solid #32323b!important;color:#d4d3dd!important;
 box-shadow:inset 0 1px rgba(255,255,255,.025)!important
}
button:not(:disabled):hover,button.sec:not(:disabled):hover,
#tlbar button.tiny:not(:disabled):hover,#tlbar .tlmenu>summary:hover,
#tlbar .tlmenu>.grp button:not(:disabled):hover{
 background:#26242c!important;border-color:#645777!important;color:#fff!important
}
#goExport,#tab_media .sect:first-child #vidBtn,#rtab_export #export,
#ctrl #play,button[aria-pressed=true].tool-toggle,#tlbar button.tool-toggle[aria-pressed=true]{
 background:linear-gradient(135deg,#694ebf,#8262da)!important;border:1px solid #957aea!important;
 color:#fbfaff!important;box-shadow:inset 0 1px rgba(255,255,255,.11),0 4px 16px rgba(85,60,161,.18)!important
}
#goExport:hover,#tab_media .sect:first-child #vidBtn:hover,#rtab_export #export:hover,#ctrl #play:hover{
 background:linear-gradient(135deg,#8569dd,#9c80f4)!important;border-color:#b29bff!important;
 box-shadow:0 6px 22px rgba(96,66,175,.22)!important
}
button:disabled{opacity:.43!important}
button.link{background:transparent!important;border:0!important;color:#a88ff2!important;box-shadow:none!important}
/* Selected toggles, lyric style options, and progress stay noticeable. */
#tlbar .tlmenu[open]>summary,#tlbar button.tool-toggle[aria-pressed=true],
#focusPreview[aria-pressed=true],#ptabs button.on,
.presets button.on,.pills button.on{
 background:#2a213b!important;border-color:#7e67b5!important;color:#e9e1ff!important
}
#tlbar .tlmenu>.grp{background:rgba(18,18,21,.98)!important;border-color:#36363f!important;box-shadow:0 24px 65px rgba(0,0,0,.65)!important}
#tlbar{background:#101013!important;border-color:#28282e!important}
#tlbar .mainactions{border-color:#303036!important}
#tlbar #tlSplit{background:#231e30!important;border-color:#655382!important;color:#e3d9f9!important}
#tlbar .tlmenu>summary>span{color:#92909c!important}
#tlbar .tlmenu .menusep{background:#2e2e35!important}
#tlbar .tlmenu>.grp select,#tlbar .tlmenu>.grp input[type=number]{background:#101013!important;border-color:#35353d!important}
/* Timeline chrome, rows, tracks: neutral studio grid; selection still purple. */
#paneT,#tlbar,#tlscroll,.tlheading,#tl,#tlRuler,#tl #laneR,#tlRuler .tlname,
#tl .tlname,.trk .tlrow .tlname,.overview-title,#tlOverview{
 background-color:#111114!important;border-color:#2a2a31!important
}
.tlheading{background:#141417!important}
#tlscroll{background:#0e0e11!important}
#tl .lane{background-color:#111114!important;
 background-image:linear-gradient(to right,rgba(140,140,155,.09) 1px,transparent 1px),linear-gradient(to right,rgba(140,140,155,.045) 1px,transparent 1px)!important}
#tlRuler,#tl #laneR{background:#17171b!important}
.tlrow,.tlrow:last-child{border-color:#28282e!important}
#tl .tlrow .tlname{background:#17171b!important;color:#c4c3cd!important;border-right-color:#303037!important}
.trk[data-trk=video]{--track-color:#76648d}
.trk[data-trk=audio]{--track-color:#8b72a1}
.trk[data-trk=text]{--track-color:#987bca}
.trk[data-trk=image]{--track-color:#88738e}
.trk[data-trk=adjust]{--track-color:#716d80}
#rowSlow{--track-color:#77717c}
#tl .vbar{background:rgba(65,57,87,.65)!important;border-color:#655579!important}
#tl .bar.mus{background:rgba(76,59,90,.65)!important;border-color:#7c648c!important}
#tl .bar.mus:hover{background:rgba(92,73,108,.72)!important}
#tl .vbar.sel,#tl .bar.sel{outline-color:#b69aff!important}
#tl .bar.mus .wave,#tl .vbar .wave{fill:#a59ab9!important}
#tl .bar.mus .wave.played,#tl .vbar .wave.played{fill:#e6dbfb!important}
#tl .bar.mus .clip-label,#tl .vbar .vt{background:rgba(11,11,14,.8)!important;border-color:rgba(192,180,217,.14)!important;color:#eeeeF5!important}
#snapGuide{background:#a88cf7!important;box-shadow:0 0 0 1px rgba(168,140,247,.2)!important}
#tlPosition{color:#d1baf8!important}
/* Status colors keep their meaning; don't force warning/error/success to purple. */
/* No styling changes to rendered videos, caption colors, or exported files. */

/* 1.6.38: optional Lite controls in the original editor. */
#workspaceMenu .workspace-menu-pop{max-height:min(76vh,650px);overflow-y:auto;overscroll-behavior:contain;min-width:285px}
#workspaceMenu .perf-master{border-color:rgba(149,119,231,.36)!important}
#workspaceMenu .perf-tag{margin-left:auto;color:#9a87d9;font-size:9px;font-weight:700;text-transform:uppercase;letter-spacing:.07em}
#workspaceMenu .perf-options{display:grid;gap:4px;margin:6px 0 5px 10px;padding-left:8px;border-left:2px solid #292632}
#workspaceMenu .perf-options label.chk.amb{padding:5px 8px;font-size:10.5px;min-height:28px}
#workspaceMenu .perf-options.lite-off{opacity:.42}
#workspaceMenu .perf-note{font-size:10px;line-height:1.45;color:#8b8997;margin:6px 3px 3px}
body.lite-ambient #vizbg{opacity:0!important;visibility:hidden!important}
body.lite-ambient #topbar .brand::before,body.lite-ambient #topbar .brand::after,
body.lite-ambient #topbar .brand #logo,body.lite-ambient #topbar .brand b,
body.lite-ambient .brand-cubes i,body.lite-ambient .nav-cube-trail i{animation:none!important}

/* v2.0.8: paged text / animation presets, no long scrolling slider. */
#rtab_style #presets.plist{max-height:min(70vh,390px);overflow:visible;display:block;padding:10px}
#rtab_style #presets.plist[hidden]{display:none}
.preset-pager{display:flex;align-items:center;justify-content:space-between;gap:8px;margin-bottom:9px}
.preset-pager>span{font-size:10.5px;font-weight:750;letter-spacing:.015em;color:#d7d4df;text-align:center;flex:1}
.preset-pager>button{width:32px;min-width:32px;height:30px;padding:0!important;text-align:center!important;border:1px solid #343239;background:#19191e;color:#ddd5ff;font-size:20px;line-height:1}
.preset-page-items{display:flex;flex-direction:column;gap:5px}
.preset-page-items>button{width:100%;min-height:33px;text-align:left}
.layout-presets{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:7px}
.layout-presets>button{min-height:34px;padding:6px 9px;border:1px solid #343239;background:#17171b;color:#dedce5;border-radius:9px;font-size:11px}
.layout-presets>button.on{border-color:#9178df!important;background:#2b2142!important;color:#f5efff!important}
.anim-preset-picker{margin:7px 0 13px;padding:11px;background:#111115;border:1px solid #343139;border-radius:12px}
.anim-preset-picker>.head{font-size:11px;font-weight:750;color:#e2ddf2;margin-bottom:8px}
.anim-preset-grid{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:6px}
.anim-preset-grid>button{min-height:36px;text-align:center;font-size:10.5px;padding:6px}
/* v2.0.11: optional project checklist, within the original View menu. */
#workflowDlg .workflow-box{width:min(630px,94vw);max-height:88vh;overflow:auto}
#workflowDlg .workflow-hint{font-size:11px;color:#a6a0b5;line-height:1.5;margin:0 0 12px}
#workflowDlg .workflow-progress{font-size:11px;color:#c6c3d4;margin-bottom:12px}
#workflowDlg .workflow-meter{margin-top:6px;height:6px;border-radius:99px;background:#292630;overflow:hidden}
#workflowDlg #workflowFill{height:100%;width:0;background:#a48bf0;transition:width .17s ease}
#workflowDlg .workflow-stage{margin:11px 0 14px}
#workflowDlg .workflow-stage h4{font-size:12px;color:#f0eafd;margin:0 0 7px;padding-bottom:6px;border-bottom:1px solid #34303d}
#workflowDlg label{display:flex;align-items:flex-start;gap:10px;padding:7px 8px;border-radius:8px;color:#d9d6e0;font-size:11px;line-height:1.4;cursor:pointer}
#workflowDlg label:hover{background:#24202c}
#workflowDlg label input{margin:1px 0 0;accent-color:#9a7ce8;flex:none}
#workflowDlg label:has(input:checked) span{color:#9995a3;text-decoration:line-through}
#workflowDlg .workflow-actions{display:flex;justify-content:flex-end;gap:8px;flex-wrap:wrap;border-top:1px solid #35303c;padding-top:12px}

/* v2.0.12: make cinematic timing editable on its own timeline block. */
#rowCinema{min-height:35px;--track-color:#9b7ff0}
#rowCinema .tlname{font-size:10px;letter-spacing:0;color:#d9ccff!important}
#rowCinema .lane{min-height:34px}
#rowCinema .bar.cinebar{top:4px!important;bottom:4px!important;height:auto!important;min-height:25px!important;
 background:linear-gradient(90deg,rgba(95,67,165,.77),rgba(153,118,237,.63))!important;
 border:1px solid #a488f0!important;border-radius:7px;box-shadow:inset 0 1px rgba(255,255,255,.13),0 1px 8px rgba(110,81,199,.12)}
#rowCinema .cinebar .clip-label{color:#fff!important;font-size:9px;line-height:1.3;padding:0 5px;white-space:nowrap;position:relative;z-index:2}
#rowCinema .cine-transition{position:absolute;z-index:1;top:0;bottom:0;pointer-events:none}
#rowCinema .cine-transition.in{left:0;background:repeating-linear-gradient(135deg,rgba(201,185,255,.19) 0 5px,rgba(255,255,255,.055) 5px 10px);border-right:1px dashed #d7c5ff}
#rowCinema .cine-transition.out{right:0;background:repeating-linear-gradient(45deg,rgba(201,185,255,.18) 0 5px,rgba(255,255,255,.07) 5px 10px);border-left:1px dashed #d7c5ff}
#rowCinema .cinebar .h{z-index:3;width:10px;opacity:.9;background:rgba(255,255,255,.22);border-left:1px solid #d4bfff;border-right:1px solid #d4bfff;cursor:ew-resize}
#rowCinema .cine-time{position:absolute;top:-17px;z-index:4;color:#c7b9e8;font-size:9px;pointer-events:none;white-space:nowrap;display:none}
#rowCinema .cine-time-start{left:0}#rowCinema .cine-time-end{right:0}
#rowCinema .cinebar:hover .cine-time{display:block}
.cinema-actions{display:grid;grid-template-columns:1fr 1fr;gap:6px;padding:12px 0 4px}
.cinema-actions #cinPreview{grid-column:1/-1;min-height:34px;border-color:#7b66bc!important;color:#eee5ff!important}
.cinema-actions .cinema-note{grid-column:1/-1;font-size:10px;color:#aaa5b8;line-height:1.55}
/* v2.0.13: navigation belongs to inspector header, never to the workspace grid.
   On screens without settings groups (e.g. Overlays), collapse it completely. */
#featureJumpBar[hidden]{display:none!important}
#rtabs{overflow:visible}
#rtabs #featureJumpBar{
 position:absolute;left:0;right:0;top:100%;z-index:12;
 display:flex;align-items:center;gap:7px;min-width:0;min-height:46px;
 padding:7px 12px;box-sizing:border-box;
 border-bottom:1px solid #302b38;background:#141216;
}
#rtabs #featureJumpBar label{flex:0 0 auto;font-size:10px;white-space:nowrap;color:#b4a8c8;font-weight:700}
#rtabs #featureJumpBar select{
 flex:1 1 auto;width:0;min-width:0;max-width:100%;height:30px;
 padding:4px 22px 4px 8px;overflow:hidden;text-overflow:ellipsis;
 font-size:10.5px;background:#101015!important;border:1px solid #37303e!important;
}
#rtabs #featureJumpBar button{
 flex:0 0 auto;padding:5px 8px!important;min-height:30px;
 font-size:10px;white-space:nowrap;
}
/* The inspector is one CSS-grid area. Shift only its active content down
   by the 46px navigator height, without creating extra grid tracks. */
#workspace:has(#featureJumpBar:not([hidden])) [id^="rtab_"].tabbody:not([hidden]){
 margin-top:142px;
}
@media(max-width:900px){
 /* Narrow screens put the inspector body at an absolute top offset.
    Clear the old 96px grid-margin here, or it doubles the header gap. */
 #rtabs #featureJumpBar{top:100%;width:100%;}
 #workspace #tab_media,#workspace #tab_lyrics,#workspace [id^="rtab_"].tabbody{
  top:96px;margin-top:0;
 }
 #workspace:has(#featureJumpBar:not([hidden])) [id^="rtab_"].tabbody:not([hidden]){
  top:148px;margin-top:0;
 }
}
#paneR .psec .head,#paneR .sect>h3{display:flex;align-items:center;justify-content:space-between;gap:6px}
#paneR .feature-group-toggle{font-size:15px!important;font-weight:650;min-width:24px;width:24px;min-height:23px;height:23px;padding:0!important;border-radius:6px!important;flex:none}
#paneR .feature-collapsed > :not(h3):not(.head){display:none!important}
#paneR .feature-attention{animation:featureAttention 1.25s ease-out}
@keyframes featureAttention{0%{outline:1px solid rgba(164,136,244,.85)}100%{outline:1px solid transparent}}
#paneR .psec,#paneR .sect{scroll-margin-top:45px}

</style></head><body>
<div id="bootScreen" aria-hidden="true">
  <div class="boot-terminal"><div class="boot-top"><span class="boot-sigil">✦</span><span>SL-ENVY / STUDIO</span><span class="boot-version">__VERSION__</span></div>
    <div class="boot-mid"><div class="boot-code-label">INITIALIZING WORKSPACE<span class="boot-cursor">_</span></div><div id="bootLines" class="boot-lines"></div></div>
    <div class="boot-bottom"><span>EDITOR ENVIRONMENT</span><span class="boot-progress"><span></span></span><span>STARTUP</span></div>
  </div>
</div>
<canvas id="vizbg" aria-hidden="true" hidden></canvas>
<i class="rz n" data-e="n"></i><i class="rz s" data-e="s"></i><i class="rz w" data-e="w"></i><i class="rz e" data-e="e"></i><i class="rz nw" data-e="nw"></i><i class="rz ne" data-e="ne"></i><i class="rz sw" data-e="sw"></i><i class="rz se" data-e="se"></i>
<svg width="0" height="0" style="position:absolute" aria-hidden="true"><filter id="glowcut" x="-80%" y="-80%" width="260%" height="260%" color-interpolation-filters="sRGB">
 <feMorphology id="haloSpread0" in="SourceAlpha" operator="dilate" radius="1" result="spread0"/>
 <feGaussianBlur id="haloBlur0" in="spread0" stdDeviation="1" result="blur0"/>
 <feFlood id="haloColor0" flood-color="#a855f7" result="ink0"/>
 <feComposite in="ink0" in2="blur0" operator="in" result="halo0"/>
 <feMorphology id="haloSpread1" in="SourceAlpha" operator="dilate" radius="1" result="spread1"/>
 <feGaussianBlur id="haloBlur1" in="spread1" stdDeviation="1" result="blur1"/>
 <feFlood id="haloColor1" flood-color="#a855f7" result="ink1"/>
 <feComposite in="ink1" in2="blur1" operator="in" result="halo1"/>
 <feMorphology id="haloSpread2" in="SourceAlpha" operator="dilate" radius="1" result="spread2"/>
 <feGaussianBlur id="haloBlur2" in="spread2" stdDeviation="1" result="blur2"/>
 <feFlood id="haloColor2" flood-color="#a855f7" result="ink2"/>
 <feComposite in="ink2" in2="blur2" operator="in" result="halo2"/>
 <feMerge result="gm"><feMergeNode in="halo0"/><feMergeNode in="halo1"/><feMergeNode in="halo2"/></feMerge>
 <feComposite in="gm" in2="SourceAlpha" operator="out"/></filter></svg>

<svg width="0" height="0" style="position:absolute" aria-hidden="true"><defs id="wdefs"></defs>
 <filter id="cpost" color-interpolation-filters="sRGB"><feComponentTransfer><feFuncR id="cpR" type="discrete" tableValues="0 1"/><feFuncG id="cpG" type="discrete" tableValues="0 1"/><feFuncB id="cpB" type="discrete" tableValues="0 1"/></feComponentTransfer></filter>
 <filter id="cduo" color-interpolation-filters="sRGB"><feColorMatrix type="matrix" values=".299 .587 .114 0 0 .299 .587 .114 0 0 .299 .587 .114 0 0 0 0 0 1 0"/><feComponentTransfer><feFuncR id="cdR" type="linear" slope="1" intercept="0"/><feFuncG id="cdG" type="linear" slope="1" intercept="0"/><feFuncB id="cdB" type="linear" slope="1" intercept="0"/></feComponentTransfer></filter>
 <filter id="cgrade" color-interpolation-filters="sRGB"><feColorMatrix id="cgM" type="matrix" values="1 0 0 0 0 0 1 0 0 0 0 0 1 0 0 0 0 0 1 0"/>
  <feComponentTransfer><feFuncR id="cgR" type="gamma" exponent="1"/><feFuncG id="cgG" type="gamma" exponent="1"/><feFuncB id="cgB" type="gamma" exponent="1"/></feComponentTransfer></filter></svg>
<div id="projdlg" class="pjmask" hidden><div class="pjbox">
 <div class="pjhead"><b id="pjTitle">Projects</b><button class="sec" id="pjClose">Close</button></div>
 <div id="pjRecover" class="pjrec" hidden><div id="pjRecTxt"></div><div class="row"><button id="pjRestore">Restore it</button><button class="sec" id="pjDiscard">Discard it</button></div></div>
 <div class="pjsave"><input id="pjName" maxlength="80" placeholder="Project name" autocomplete="off" aria-label="Project name"><button id="pjSave" title="Ctrl+S">Save project</button></div>
 <div class="pjnewbar"><button type="button" class="sec" id="pjNew">+ New empty project</button><button type="button" class="sec" id="pjNewVideo">+ New from video</button><input type="file" id="pjNewVideoFile" accept="video/*" hidden></div>
 <div id="pjDropZone" class="pjdrop" tabindex="0" role="button" aria-label="Drop a video here to create a named project">Drop a video here to create a new project <small>Or choose “New from video” above. Rename it anytime.</small></div>
 <div class="pjsectionlabel">Saved projects <span id="pjCount"></span></div>
 <div id="pjList"></div>
 <div class="pjfoot"><button class="sec" id="pjOpenFile">Open a .lyricsproj file...</button><input type="file" id="pjFile" accept=".lyricsproj" hidden><span id="pjNote" class="note"></span></div>
</div></div>
<div id="workflowDlg" class="pjmask" hidden role="dialog" aria-modal="true" aria-labelledby="workflowTitle">
 <div class="pjbox workflow-box">
  <div class="pjhead"><b id="workflowTitle">Project checklist</b><button type="button" class="sec" id="workflowClose">Close</button></div>
  <p class="workflow-hint">Manual steps for your current edit. Check items as you finish; your progress is stored per project on this PC.</p>
  <div class="workflow-progress"><span id="workflowLabel">0 of 18 completed</span><div class="workflow-meter"><div id="workflowFill"></div></div></div>
  <div id="workflowItems"></div>
  <div class="workflow-actions"><button class="sec" id="workflowCopy">Copy checklist</button><button class="sec" id="workflowReset">Reset project checklist</button></div>
 </div>
</div>
<header id="topbar">
 <div class="brand"><img id="logo" alt="" src="__LOGO__"><span>Sl-<b>Envy</b></span><span class="brand-cubes" aria-hidden="true"><i></i><i></i><i></i></span></div>
 <span class="tbsep"></span>
 <div class="projectchip"><span class="projectdot"></span><span class="tbname" id="projname">No video loaded</span></div>
 <span id="autoNote" title="Your work is saved automatically every minute while it has unsaved changes"></span>
 <div class="spacer"></div>
 <button id="paletteLaunch" title="Find a tool or action (Ctrl+K)" aria-keyshortcuts="Control+K" aria-label="Open command palette"><span class="searchglyph" aria-hidden="true">⌕</span><span class="searchtext">Search actions</span><kbd>Ctrl K</kbd></button>
  <button class="sec pshow" id="showR" title="Show or hide the inspector" aria-label="Show or hide inspector"><span class="ui-icon" aria-hidden="true">▥</span><span>Inspector</span></button>
 <details id="workspaceMenu">
  <summary title="Workspace and preview options" aria-label="View options"><span class="view-label">View</span></summary>
  <div class="workspace-menu-pop">
   <div class="menu-heading">Preview</div>
   <label class="chk amb" title="Subtle sound-reactive bars behind the translucent editor panels; editor-only, not part of the export"><input type="checkbox" id="vizBg" checked> Background audio visualizer</label>
   
   <label class="chk amb" title="Use an editing-only preview copy; high-FPS sources retain their source FPS. Lite Mode creates a 720p copy. Exports always use the original video."><input type="checkbox" id="pxOn" checked> Preview proxy (source FPS)</label>
   <div class="menu-divider"></div>
   <div class="menu-heading">Performance</div>
   <label class="chk amb perf-master" title="Reduce preview processing on less powerful PCs without changing export quality or source FPS"><input type="checkbox" id="liteMode"> Lite Mode <span class="perf-tag">optional</span></label>
   <div class="perf-options" id="perfOptions">
    <label class="chk amb" title="Use a 720p H.264 preview copy when the preview proxy setting above is enabled. Rebuilt in the background; original video stays available."><input type="checkbox" id="liteProxy" checked> 720p Lite proxy</label>
    <label class="chk amb" title="Use a lower-resolution motion-blur canvas while playing. Original video remains visible at its source cadence."><input type="checkbox" id="liteBlur" checked> Lightweight blur preview</label>
    <label class="chk amb" title="Render expensive neon and edge-mask effects at lower resolution and frequency while playing; paused view and export stay higher quality."><input type="checkbox" id="liteNeon" checked> Lower-cost neon preview</label>
    <label class="chk amb" title="Reduce timeline updates and caption-refresh workload while video plays; playback FPS is not capped."><input type="checkbox" id="liteTimeline" checked> Relax timeline updates</label>
    <label class="chk amb" title="Pause ambient visualizer and nonessential interface animation while Lite Mode is active."><input type="checkbox" id="liteAmbient" checked> Pause ambient animations</label>
   </div>
   <p class="perf-note">Preview only. Your source FPS, video effects and export quality stay unchanged.</p>
   <div class="menu-divider"></div>
   <button class="sec tiny" id="workflowBtn" title="Project workflow checklist">Project checklist...</button>
   <button class="sec tiny" id="kbHelp" title="Keyboard shortcuts (?)">Keyboard shortcuts</button>
   <button class="sec tiny" id="updBtn" title="Pick a newer app.py you downloaded; it is installed and Sl-Envy restarts">Update app... (version __VERSION__)</button>
   <button class="sec tiny" id="updBack" title="Go back to the version before the last update">Undo last update</button>
   <input type="file" id="updFile" accept=".py" hidden>
   <button class="sec tiny" id="quitBtn" title="Stop the Sl-Envy server now">Quit Sl-Envy</button>
  </div>
 </details>
 <button id="goExport">Export</button>
 <span id="wincap"><button class="wc" id="wcMin" title="Minimize">&#8211;</button><button class="wc" id="wcMax" title="Maximize / restore (or double-click the top bar)">&#9633;</button><button class="wc wcx" id="wcClose" title="Close Sl-Envy">&#10005;</button></span>
</header>

<div id="workspace">

<!-- WORKFLOW RAIL + CONTEXTUAL INSPECTOR -->
<aside class="pane" id="paneL">
 <nav class="ptabsbar" id="ltabs" aria-label="Editor workspaces">
  <div class="railbrand"><span class="railbrand-mark" aria-hidden="true">✦</span><span class="railbrand-copy">WORKSPACE<small>CREATIVE EDITOR</small></span><span class="railbrand-dot" aria-hidden="true"></span></div>
 <div class="navlabel">Create</div>
  <button data-t="media" data-label="Media" title="Media" class="on"><span class="navicon" aria-hidden="true"><svg viewBox="0 0 24 24"><rect x="3.5" y="5" width="17" height="14" rx="2"/><path d="m9 9 6 3-6 3z"/></svg></span><span class="navcopy"><b>Media</b><small>Video &amp; audio</small></span><span class="navstep">1</span></button>
  <button data-t="lyrics" data-label="Lyrics" title="Lyrics"><span class="navicon" aria-hidden="true"><svg viewBox="0 0 24 24"><path d="M5 7h14M5 12h10M5 17h12"/></svg></span><span class="navcopy"><b>Lyrics</b><small>Words &amp; timing</small></span><span class="navstep">2</span></button>
  <div class="navlabel">Design</div>
  <button data-t="style" data-label="Style" title="Style"><span class="navicon" aria-hidden="true"><svg viewBox="0 0 24 24"><path d="M5 18 10.5 5h3L19 18M7.2 13h9.6"/></svg></span><span class="navcopy"><b>Style</b><small>Text &amp; presets</small></span></button>
  <button data-t="video" data-label="Video FX" title="Video effects"><span class="navicon" aria-hidden="true"><svg viewBox="0 0 24 24"><path d="M12 3v4M12 17v4M3 12h4M17 12h4M5.6 5.6l2.8 2.8M15.6 15.6l2.8 2.8M18.4 5.6l-2.8 2.8M8.4 15.6l-2.8 2.8"/><circle cx="12" cy="12" r="3"/></svg></span><span class="navcopy"><b>Video FX</b><small>Color &amp; motion</small></span></button>
  <button data-t="image" data-label="Overlays" title="Overlays"><span class="navicon" aria-hidden="true"><svg viewBox="0 0 24 24"><rect x="4" y="4" width="13" height="13" rx="2"/><path d="M8 20h10a2 2 0 0 0 2-2V8"/></svg></span><span class="navcopy"><b>Overlays</b><small>Images &amp; layers</small></span></button>
  <button data-t="anim" data-label="Animate" title="Animate"><span class="navicon" aria-hidden="true"><svg viewBox="0 0 24 24"><path d="M5 18 10 13l3 3 6-8"/><path d="M15 8h4v4"/></svg></span><span class="navcopy"><b>Animate</b><small>Keyframes &amp; timing</small></span></button>
  <div class="navlabel">Finish</div>
  <button data-t="export" data-label="Export" title="Export"><span class="navicon" aria-hidden="true"><svg viewBox="0 0 24 24"><path d="M12 16V4M7.5 8.5 12 4l4.5 4.5"/><path d="M5 14v5h14v-5"/></svg></span><span class="navcopy"><b>Export</b><small>Render output</small></span><span class="navstep">3</span></button>
  <div class="railfoot"><div class="railfootTitle">Your project</div><button class="sec" id="projBtn" title="Save or open a project (Ctrl+S saves)">Projects <span>Ctrl S</span></button><button class="sec" id="libHandle" title="Open your Medal clips">Medal clips <span>↗</span></button><div class="railtip"><i></i>Changes save automatically</div></div>
 </nav>

 <div class="tabbody" id="tab_media">
  <div class="sect"><h3>Media</h3>
   <div class="btnrow" style="margin-top:0">
    <button class="sec" id="vidBtn">Open video</button>
    <button class="sec" id="vidAddBtn" title="Put another video on the timeline. It goes in empty space at the playhead if it fits, otherwise after the last clip. You can drag and trim it afterwards.">Add video</button>
    <button class="sec" id="musBtn" title="Add a song. You can pick several files at once.">Add audio</button>
   </div>
   <input type="file" id="vidFile" accept="video/*" hidden>
   <input type="file" id="vidAddFile" accept="video/*" multiple hidden>
   <input type="file" id="musFile" accept="audio/*,video/*" multiple hidden>
   <div class="note" id="acheck"></div>
   <div id="musbox" hidden>
    <div class="fgrid" style="margin-top:8px">
     <label class="span2">Song<select id="mtrack"></select></label>
     <label class="span2">Music in the video<select id="mmode">
      <option value="replace">Replace the video's music</option>
      <option value="mix">Mix with the video's sound</option>
      <option value="off">Don't use it in the video</option></select></label>
     <label class="chk span2"><input type="checkbox" id="endAtAudio" checked> End video at the last audio track's end</label>
     <label>Volume (this song) <span><output id="mvo">100</output>%</span><input type="range" id="mvol" min="0" max="100" step="5" value="100"></label>
     <label>Offset (s)<input type="number" id="mdelta" step="0.01" value="0"></label>
     <label class="fade-control span2">Fade in <span><output id="mfiOut">0.0</output> s</span><input type="range" id="mfi" min="0" max="1" step="0.1" value="0" aria-label="Music fade in duration"></label>
     <label class="fade-control span2">Fade out <span><output id="mfoOut">0.0</output> s</span><input type="range" id="mfo" min="0" max="1" step="0.1" value="0" aria-label="Music fade out duration"></label>
     <button class="sec span2" id="mAlign">Auto-match to the video's sound</button>
     <button class="sec span2" id="mRemove">Remove this song</button>
    </div>
    <div class="note" id="mnote"></div>
   </div>
   <div class="note" id="vnote">Pick a video to start editing. Use Export → Preview export to review the rendered video.</div>
  </div>

  <div class="sect" id="hlPanel" hidden>
   <h3>Highlights</h3>
   <div class="xgrid">
    <label>Analyze<select id="hlScope"><option value="timeline">Whole timeline</option><option value="clip">Selected clip</option></select></label>
    <label>Sensitivity <span id="hlSensitivityValue">50</span><input id="hlSensitivity" type="range" min="0" max="100" value="50"></label>
    <label>Seconds before<input id="hlBefore" type="number" min="0" max="30" step="0.1" value="3"></label>
    <label>Seconds after<input id="hlAfter" type="number" min="0" max="30" step="0.1" value="3"></label>
   </div>
   <div class="row"><button id="hlAnalyze" type="button">Analyze</button><button class="sec" id="hlCancel" type="button" hidden>Cancel</button>
    <button class="sec" id="hlApply" type="button">Cut to highlights</button></div>
   <div class="note" id="hlStatus" role="status"></div>
   <div id="hlResults" class="note"></div>
  </div>
  <div class="sect"><h3>Make lyrics</h3>
   <div class="fgrid">
    <label>Model<select id="model">
     <option value="tiny">tiny (fastest)</option><option value="base">base</option>
     <option value="small" selected>small (balanced)</option><option value="medium">medium</option>
     <option value="large-v3">large-v3 (most accurate, slow)</option></select></label>
    <label>Language<select id="lang"><option value="auto">Auto-detect</option>
     <option value="en">English</option><option value="tl">Filipino / Tagalog</option>
     <option value="es">Spanish</option><option value="ko">Korean</option><option value="ja">Japanese</option>
     <option value="zh">Chinese</option><option value="fr">French</option><option value="de">German</option></select></label>
    <div class="pillfield span2"><span>Lyric style</span>
     <div class="presets pills" id="chunkPills"></div>
     <select id="chunk" hidden>
     <option value="impact" selected>Impact (1-3 words, timed to the voice)</option>
     <option value="word">One word at a time</option>
     <option value="line">Full lines (classic)</option></select></div>
    <label>Lead-in (s)<input id="lead" type="number" step="0.01" min="0" max="0.5" value="0.08" title="Show each chunk this much BEFORE the word is heard, so it is fully visible on the beat"></label>
    <details class="adv span2"><summary>More options</summary><div class="fgrid">
    <label class="span2">Hint (optional): tricky words or names
     <input id="prompt" placeholder="e.g. retweeting, picket signs, petitions"></label>
    <label class="chk span2"><input type="checkbox" id="vocals"> Isolate vocals (needs demucs)</label>
    <label class="chk span2" title="Moves each word to the real start of the sound and trims words stretched over silence"><input type="checkbox" id="snap" checked> Snap words to the audio (tighter sync)</label>
    <label class="chk span2" title="Every line gets a confidence meter: High, Medium or Low. Only Low lines are checked against published lyrics online (LRCLIB) for the song(s) listed below, and misheard words are fixed."><input type="checkbox" id="verifyOnline" checked> Check Low-confidence lines against published lyrics online</label>
    </div></details>
   </div>
   <details class="lyrbox" style="margin:8px 0 0">
    <summary style="cursor:pointer;color:var(--mut)">Paste the full lyrics to double-check the model (optional)</summary>
    <textarea id="lyr" rows="6" style="width:100%;margin-top:6px" placeholder="Paste the real lyrics here. After making lyrics, any misheard words are fixed using these (the timing still comes from the audio). [Chorus] tags are ignored. Two songs in one video? Paste both, with a line of ===== between them."></textarea>
    <div class="row tight" style="margin-top:4px"><button class="sec tiny" id="lyrFix" title="Correct the lines you already have in the Lyrics tab using the pasted lyrics">Fix current lines with these lyrics</button><span class="note" id="lyrMsg" style="margin:0"></span></div>
   </details>
   <div class="btnrow">
    <button id="mLyrics" hidden>Make lyrics from the music file</button>
    <label class="chk" id="mlimitbox" hidden title="Works out which part of the song the video uses (using the Auto-match position and the video length) and only makes lyrics for that part"><input type="checkbox" id="mlimit" checked> Only the part of the song the video uses</label>
    <button id="vidLyrics" hidden>Make lyrics from the video's audio</button>
   </div>
   <div id="status" class="note">Choose a music file above, then press "Make lyrics from the music file".</div>
   <div class="sect" id="onlineLyrics" style="margin-top:10px">
    <h3>Search published lyrics online</h3>
    <div class="fgrid">
     <label>Song title<input id="lySearchTitle" placeholder="Song title"></label>
     <label>Artist<input id="lySearchArtist" placeholder="Artist name"></label>
     <button class="sec span2" id="lySearchBtn">Search online lyrics</button>
    </div>
    <div id="songExtra"></div>
    <div class="btnrow">
     <button class="sec tiny" id="songAdd" title="The video has another song: add its title so both are checked">+ Add another song</button>
    </div>
    <div class="note" id="lySearchNote" aria-live="polite">Searches the LRCLIB community database. The titles above are also used by "Verify with published lyrics online" (add every song that is in the video). With no title, the file name is used. Results are not guaranteed to be official, so the app only keeps lyrics that fit what it hears.</div>
    <div id="lySearchResults" class="fgrid" style="margin-top:6px"></div>
   </div>
   <div class="note">Already have lyrics? <button class="link" id="loadSrt">Load an .srt file</button></div>
   <input type="file" id="srtFile" accept=".srt,.txt" hidden>
  </div>
 </div>

 <div id="libDrawer" hidden>
  <div class="libhead"><b>Medal clips</b><button id="libMin" title="Minimize">&#8211;</button></div>
  <div class="sect">
   <div class="libtop"><input id="libFolder" placeholder="Folder where Medal saves clips" spellcheck="false"><button class="sec" id="libSet">Use</button></div>
   <div class="libtop" style="margin-top:6px"><input id="libSearch" placeholder="Search clips"><select id="libSort" title="Sort"><option value="new">Newest</option><option value="old">Oldest</option><option value="name">Name</option><option value="big">Largest</option></select><button class="sec" id="libRefresh" title="Look for new clips">Refresh</button></div>
   <div class="libtop" style="margin-top:6px"><select id="libGame" title="Which game" style="flex:1;min-width:0"><option value="">All games</option></select><select id="libLen" title="How long" style="flex:1;min-width:0"><option value="">Any length</option><option value="s">Under 30 sec</option><option value="m">30 sec - 1 min</option><option value="l">1 - 2 min</option><option value="x">Over 2 min</option></select><button class="sec" id="libClear" title="Clear search and filters">Clear</button></div>
   <div class="note" id="libNote"></div>
  </div>
  <div id="libGrid"></div>
 </div>

 <div class="tabbody flexcol" id="tab_lyrics" hidden>
  <div class="lytools">
   <div class="row tight"><span class="gl">Find &amp; replace</span>
    <input id="find" placeholder="Find" style="flex:1;min-width:90px">
    <input id="repl" placeholder="Replace with" style="flex:1;min-width:90px">
    <button class="sec tiny" id="rep">Replace all</button>
   </div>
   <div class="row tight"><span class="gl">Lines</span>
    <button class="sec tiny" id="addLine" title="Add a new line starting at the video playhead">+ Line at playhead</button>
    <button class="sec tiny" id="dlSrt">Download .srt</button>
    <button class="sec tiny" id="verifyOnlineBtn" title="Check the Low-confidence lines (or lines with no rating) against published lyrics online. Shift-click to check every line.">Verify online</button>
    <button class="sec tiny" id="undo" disabled title="Undo the last change (Ctrl+Z)">Undo</button>
    <button class="sec tiny" id="redo" disabled title="Redo (Ctrl+Shift+Z or Ctrl+Y)">Redo</button>
   </div>
   <div class="row tight"><span class="gl">Timing</span>
    <button class="sec tiny" id="tidy" title="Fix overlaps, too-short lines and blank flashes between lines that follow each other">Tidy timings</button>
    <button class="sec tiny" id="snapBtn" title="Move each line's start to the real start of the sound in the music / video audio. Works on any lyrics, including a loaded .srt. Best with a clean music file.">Snap to audio</button>
    <button class="sec tiny" id="nudgeM" title="Show every line 0.05 s earlier">&#9664; Earlier</button>
    <button class="sec tiny" id="nudgeP" title="Show every line 0.05 s later">Later &#9654;</button>
    <span class="note" style="margin:0">Shift: <b id="offv">0.00</b> s</span>
   </div>
   <div class="row tight"><span class="gl">Looks</span>
    <label style="flex-direction:row;align-items:center;gap:6px">Mix looks
     <select id="mixMode"><option value="alt">Alternate lines</option><option value="pair">Every 2 lines</option>
      <option value="rand">Random</option><option value="main">Reset all to Main</option></select></label>
    <button class="sec tiny" id="mixBtn">Apply</button>
   </div>
   <div id="selbar" hidden title="Tick the box on a line, or click bars on the timeline (Ctrl = add one, Shift = range). Drag a selected bar to move all selected lines together.">
    <span id="selN">0 selected</span>
    <button class="sec tiny" id="selAll" title="Select every line">All</button>
    <button class="sec tiny" id="selNone" title="Clear the selection (Esc)">None</button>
    <button class="sec tiny" id="selDel" title="Delete the selected lines (Del)">Delete</button>
    <button class="sec tiny" id="selMerge" title="Join the selected lines into one line">Merge</button>
    <button class="sec tiny" id="selEarlier" title="Show the selected lines 0.1 s earlier">&#9664; 0.1s</button>
    <button class="sec tiny" id="selLater" title="Show the selected lines 0.1 s later">0.1s &#9654;</button>
    <select id="selLook" title="Give the selected lines a look" hidden></select>
    <span id="tagSw" title="Color the selected lines. A color is a group label you can select again later."></span>
    <span id="tagChips" title="Click a color to select every line in that group"></span>
   </div>
   <div class="row tight" id="confbar" hidden>
    <span class="note" id="confSum" style="margin:0"></span>
    <label style="flex-direction:row;align-items:center;gap:6px">Show <select id="confFilter"><option value="all">all lines</option><option value="review">Medium and Low</option><option value="low">Low only</option></select></label>
   </div>
   <div class="note" id="cnote" style="margin:0">No lyrics yet. Make them in the Media tab or load an .srt.</div>
  </div>
  <div id="cues"></div>
 </div>
 <div class="grip r" id="gripL"></div>
</aside>

<!-- CENTER: preview -->
<section class="pane" id="paneC">
 <div class="centerbar"><div><span class="eyebrow">CANVAS</span><h2>Preview</h2></div><div class="center-actions"><span class="previewbadge"><i></i>Live <span id="pvFrameRate" class="preview-frame-rate" title="Actual presented preview frames per second; limited by display refresh, decoder, and browser">— fps</span></span><button type="button" id="focusPreview" title="Focus on the preview (Alt+P)" aria-keyshortcuts="Alt+P" aria-pressed="false"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M8 3H4a1 1 0 0 0-1 1v4m13-5h4a1 1 0 0 1 1 1v4M3 16v4a1 1 0 0 0 1 1h4m13-5v4a1 1 0 0 1-1 1h-4"/></svg><span class="focus-label">Focus</span></button></div></div>
 <div id="player">
  <div id="stagerow"><div class="sbar" id="sbL" title="Preview volume (only for listening here, the export keeps its own levels)"><svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M11 5 6 9H3v6h3l5 4z"/><path d="M15.5 8.5a5 5 0 0 1 0 7M18.5 5.5a9 9 0 0 1 0 13"/></svg><input type="range" id="pvol" min="0" max="100" step="1" value="100" aria-label="Preview volume"></div>
  <div id="stagewrap"><div id="stage"><canvas id="mb"></canvas><div id="fadeov"></div><div id="fxvig"></div><div id="fxgrain"></div><div id="fxbar1"></div><div id="fxbar2"></div><div id="imgs"></div><div id="lybg" aria-hidden="true"></div><canvas id="lcv"></canvas><div id="ov"><div id="line" title="Click to edit this line right here"><span id="lg"></span><span id="lo"></span><span id="lf"></span></div></div>
   <div id="empty" role="button" tabindex="0" aria-label="No video loaded. Click or press Enter to open a video."><div class="nanobot-slot" aria-hidden="true"></div><canvas id="nanobotSphere" aria-hidden="true"></canvas><div class="emptymeta" aria-hidden="true"><h3>Preview ready for your next clip</h3><p>Click anywhere to open a video, or drag one into the editor.</p><small>Lyrics, styling, and timeline tools stay ready while the preview waits.</small></div><button id="emptyBtn" type="button" hidden tabindex="-1" aria-hidden="true">Open video</button><button id="emptyMedal" type="button" hidden tabindex="-1" aria-hidden="true">Browse clips</button></div></div></div>
  <div class="sbar" id="sbR" title="Preview size (only changes how big the preview is here, not the export)"><svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15 3h6v6M9 21H3v-6M21 3l-7 7M3 21l7-7"/></svg><input type="range" id="pscale" min="40" max="100" step="5" value="100" aria-label="Preview size"></div></div>
  <div id="ctrl"><button class="sec" id="play">Play</button><input type="range" id="seek" min="0" max="1000" value="0"><span id="time">0:00 / 0:00</span><button class="sec" id="posReset" title="Put the lyrics back to their default position">Reset position</button><button class="sec" id="posInfo" title="About the preview and dragging lyrics">?</button><button class="sec" id="fs" title="Fullscreen (or double-click the video)">Fullscreen</button></div>
  <div class="note" id="posnote"><span id="posTxt">Drag lyrics to position them for export. The preview uses browser text rendering; FFmpeg renders the final text separately, so font metrics, outlines/glow, and highly saturated colors may look slightly different. On an active lyric line, the preview shows that line's saved look. <button class="link" id="posHide" title="Hides this note until you reload the page">Hide note</button></span> <button class="link" id="posShow" hidden>Show note</button></div>
 </div>
</section>

<!-- RIGHT: inspector -->
<aside class="pane" id="paneR">
 <div class="ptabsbar" id="rtabs"><div class="inspectorHeading"><span id="inspectorEyebrow">CREATE · STEP 1</span><h2 id="inspectorTitle">Media</h2><p id="inspectorDesc">Bring in your video and music, then create timed lyrics.</p></div><button data-t="style">Style</button><button data-t="video">Video FX</button><button data-t="image">Image</button><button data-t="anim">Animate</button><button data-t="export">Export</button>
  <div id="featureJumpBar" hidden><label for="featureJump">Jump to</label><select id="featureJump" aria-label="Jump to a setting group"></select><button id="featureExpand" class="sec tiny" title="Show all groups in this tab">Expand all</button></div>
 </div>
 <div class="tabbody" id="rtab_style">
  <div class="sect"><h3>Preset</h3>
  <div class="pmenu">
   <button class="sec" id="pToggle" type="button" aria-expanded="false">Presets &#9662; <span id="pCur"></span></button>
   <div class="presets plist" id="presets" hidden></div>
  </div>
  <div class="pscope" id="pscope"><span class="pl">Presets change:</span></div>
  </div>
  <div class="sect"><h3>Lyric row layout</h3>
   <div class="note" style="margin:0 0 8px">Stack a phrase into equal rows — e.g. THE / FOR / YES. Applies to preview and export.</div>
   <div id="layoutPresets" class="layout-presets" role="group" aria-label="Lyric row layout"></div>
  </div>
  <div class="sect"><h3>Text look</h3>
  <div class="looks">
   <label>Editing<select id="lookSel"></select></label>
   <button class="sec" id="lookNew" title="Add another text look (copies the main style)">+ New look</button>
   <button class="sec" id="lookDel">Delete look</button>
  </div>
  <div class="note" id="looknote" style="margin:0"></div>
  </div>
  <div id="ptabs"></div>
  <div id="panel"></div>
 </div>

 <div class="tabbody" id="rtab_video" hidden><div class="note" style="margin:0 0 10px">Video effects apply to the exported picture. For slow motion, use the Slow-mo lane in the timeline: it slows only the part of the video where its bar sits. Heavy motion interpolation can make exports take longer.</div><div id="videoPanel"></div></div>

 <div class="tabbody" id="rtab_image" hidden>
  <div id="imgprops"><div class="note">No image selected. Use "Add image..." in the timeline toolbar, then click an image bar to edit it here.</div></div>
 </div>
 <div class="tabbody" id="rtab_anim" hidden><div id="animpanel"></div></div>

 <div class="tabbody" id="rtab_export" hidden>
  <div class="sect"><h3>Output</h3><div class="xgrid">
   <label>What to export<select id="xmode">
    <option value="lyrics">Video with lyrics</option>
    <option value="clean">Video without lyrics</option></select></label>
   <label>Post to<select id="xplat" title="Applies the right size, frame rate, bitrate and audio for the app, and keeps the file under its upload limit.">
    <option value="" selected>Custom (my own settings)</option>
    <option value="tiktok">TikTok</option>
    <option value="tiktok_android">TikTok from an Android phone (72 MB limit)</option>
    <option value="reels">Instagram Reel</option>
    <option value="story">Instagram Story</option></select></label>
   <div class="note" id="xplatnote" hidden></div>
   <label>Output size<select id="xres" title="Upscales with a sharp Lanczos filter. A bigger size also gets a much higher bitrate on sites like YouTube, so it looks sharper there.">
    <option value="0" selected>Same as the video</option>
    <option value="1440">1440p (2560x1440)</option>
    <option value="2160">4K (3840x2160)</option></select></label>
   <label>Frame rate / smoothness<select id="xfps" title="Smooth looks add in-between frames with motion estimation. Export is slower.">
    <option value="style" selected>Use the Motion blur setting (Style tab)</option>
    <option value="src">Keep the video's own frame rate</option>
    <option value="smooth60">60 fps smooth (in-between frames, sharp)</option>
    <option value="soft60">60 fps extra smooth: looks like 120+ (soft motion)</option>
    <option value="90">90 fps (not accepted by TikTok / Instagram)</option>
    <option value="120">120 fps (not accepted by TikTok / Instagram)</option>
    <option value="144">144 fps (not accepted by TikTok / Instagram)</option></select></label>
  </div></div>
  <div class="sect"><h3>Quality</h3><div class="xgrid">
   <label>Quality<select id="xq">
    <option value="high">High</option>
    <option value="max" selected>Maximum (larger file; closest to source)</option>
    <option value="fast">Fast (smaller file)</option></select></label>
   <label>Bitrate<select id="xbr" title="Higher = bigger file and fewer compression blocks, especially in dark or busy scenes.">
    <option value="1" selected>Auto</option>
    <option value="1.5">x1.5 (sharper)</option>
    <option value="2">x2 (high)</option>
    <option value="3">x3 (very high)</option></select></label>
   <label>Hardware acceleration<select id="xenc">
    <option value="auto" selected>NVIDIA GPU (NVENC) - faster, less CPU load</option>
    <option value="cpu">CPU (x264) - software encoding</option></select></label>
  </div></div>
  <div class="sect"><h3>File</h3><div class="xgrid">
   <label>Export filename (without .mp4)<input type="text" id="xname" maxlength="120" placeholder="My_lyrics_video" autocomplete="off"></label>
   <label class="chk"><input type="checkbox" id="xfx" checked> Include video effects</label>
   <label class="chk"><input type="checkbox" id="xedit" checked> Include images and cuts</label>
  </div></div>
  <div class="row"><button id="export" disabled>Export video...</button><button class="sec" id="renderPreview" type="button" disabled>Preview export</button><button id="cancelExport" type="button" hidden>Cancel export</button></div>
  <div id="eprog" hidden><div class="pbar"><div id="epfill"></div></div></div>
  <div id="estatus" class="note">NVIDIA GPU encoding is selected by default when FFmpeg supports NVENC. If it is unavailable or fails, the app falls back to CPU encoding. Requires FFmpeg (winget install Gyan.FFmpeg).</div>
  <div class="sect" id="qsect"><h3>Export queue</h3>
   <div class="note">Line up several versions of this video and let them render one after another. Each uses the settings above as they are when you add it.</div>
   <div class="xgrid">
    <label>Frame<select id="qAspect">
     <option value="native">Same as the editor</option>
     <option value="16x9">YouTube 16:9 (1920x1080)</option>
     <option value="9x16">Shorts / TikTok / Reels 9:16 (1080x1920)</option>
     <option value="1x1">Square 1:1 (1080x1080)</option>
     <option value="4x5">Portrait 4:5 (1080x1350)</option></select></label>
    <label>Video in the frame<select id="qFit">
     <option value="fit">Show the whole picture (black bars)</option>
     <option value="fill">Fill the frame (crops the edges)</option></select></label>
   </div>
   <div class="row"><button class="sec" id="qAdd">Add to queue</button><button id="qRun" disabled>Run queue</button><button class="sec" id="qStop" hidden>Stop</button><button class="sec" id="qClear" disabled>Clear</button></div>
   <div id="qMsg" class="note" hidden></div>
   <div id="qList"></div>
  </div>
 </div>
 <div class="grip l" id="gripR"></div>
</aside>

<!-- BOTTOM: timeline -->
<section class="pane" id="paneT" aria-label="Timeline">
 <div class="grip t" id="gripT"></div>
 <div class="tlheading">
  <h2>Timeline</h2>
  <div id="tlPosition"><span id="tlTime">00:00.00</span> <small>/ <span id="tlDuration">00:00.00</span></small></div>
  <div class="note" id="tlnote">Add a video to start editing.</div>
  <div class="grp historytools"><button class="sec tiny" id="tlUndo" disabled title="Undo the last change (Ctrl+Z)">↶ Undo</button><button class="sec tiny" id="tlRedo" disabled title="Redo (Ctrl+Shift+Z or Ctrl+Y)">↷ Redo</button></div>
 </div>
 <div id="tlbar">
  <div class="grp mainactions">
   <button class="tiny" id="tlSplit" title="Split the clip under the playhead in two (S)">Split</button>
   <button class="sec tiny" id="tlDel" title="Cut out or restore the clip under the playhead (D)">Cut clip</button>
  </div>
  <details class="tlmenu"><summary>Clip <span>⌄</span></summary><div class="grp">
   <span class="gl">Clip tools</span>
   <button class="sec tiny" id="hlFind">Auto-find highlights</button>
   <button class="sec tiny" id="hlReview">Review highlights</button>
   <button class="sec tiny" id="hlCut">Cut to highlights</button>
   <span class="menusep"></span>
   <button class="sec tiny" id="tlJoin" title="Merge the clip under the playhead with the next one">Join with next</button>
   <button class="sec tiny" id="tlReset" title="Bring back every cut-out clip and re-join clips that were split">Reset cuts</button>
   <button class="sec tiny" id="tlGaps" title="Close every gap between the video clips">Close gaps</button>
   <button class="sec tiny" id="tlSplitAud" title="Split the sound of the selected clip (or the one under the playhead) into its own audio track, so you can move, trim or delete it separately">Split audio</button>
   <button class="sec tiny" id="tlAddVid" title="Put another video on the timeline: at the playhead if it is in empty space with enough room, otherwise after the last clip">Add video</button>
  </div></details>
  <details class="tlmenu"><summary>Audio <span>⌄</span></summary><div class="grp"><span class="gl">Music</span>
   <button class="sec tiny" id="mAdd" title="Add another song (pick several files at once if you like)">Add song</button>
   <button class="sec tiny" id="mTrim" title="Cut the song at the playhead. Before the middle of the song bar it cuts the start, after the middle it cuts the end. You can also right-click a song bar.">Trim here</button>
   <button class="sec tiny" id="mReset" title="Use the whole song again">Use full song</button>
  </div></details>
  <details class="tlmenu" title="Add an image or an adjustment layer to the timeline"><summary>Layers <span>⌄</span></summary><div class="grp"><span class="gl">Overlays</span><button class="tiny" id="imgAdd">Add image...</button><span class="menusep"></span><span class="gl">Color &amp; effects</span><button class="sec tiny" id="adjAdd">Add adjustment</button><p class="menunote">Adjustment layers change the picture only where their bar sits on the timeline.</p></div></details>
  <details class="tlmenu"><summary>Effects <span>⌄</span></summary><div class="grp" title="Slow motion slows the picture only where its bar sits on the Slow-mo lane. Music, lyrics and the video length stay the same. You can also double-click or right-click the Slow-mo lane."><span class="gl">Slow motion</span><button class="sec tiny" id="slAdd" title="Add a slow-motion bar at the playhead. Its lane appears in the timeline only once you add one.">Add at playhead</button><label>Speed<select id="slSpeed" title="Speed of the selected slow-mo bar (and of new ones)"><option value="0.75">0.75x subtle</option><option value="0.5" selected>0.5x half</option><option value="0.25">0.25x extreme</option></select></label><label>Smoothing<select id="slMode" title="How the in-between frames are made when the video is exported slowed down. Smooth flow looks best for fast game footage; the preview here always shows the real frames."><option value="flow" selected>Smooth flow</option><option value="blend">Soft blend</option><option value="frames">Plain frames</option></select></label><button class="sec tiny" id="slDel" title="Remove the selected slow-mo bar" disabled>Remove selected</button>
   <span class="menusep"></span><span class="gl">Selected clip fade</span>
   <label class="fade-control">Fade in <span><output id="vfiOut">0.0</output> s</span><input type="range" id="vfi" min="0" max="1" step="0.1" value="0" aria-label="Video fade in duration"></label>
   <label class="fade-control">Fade out <span><output id="vfoOut">0.0</output> s</span><input type="range" id="vfo" min="0" max="1" step="0.1" value="0" aria-label="Video fade out duration"></label></div></details>
  <details class="tlmenu track-menu"><summary>Tracks <span>⌄</span></summary><div class="grp"><div id="trkbar" aria-label="Track controls"></div><div id="tlLegend" hidden></div></div></details>
  <div class="grp tlviewtools"><button class="sec tiny tool-toggle" id="tlSnap" aria-pressed="false" title="Toggle snapping for music, lyrics, images and effects. Video clips always snap to nearby video clip edges; hold Alt while dragging to bypass snapping.">Snap</button><button class="sec tiny tool-toggle" id="tlFollow" aria-pressed="true" title="Keep the playhead visible during playback">Follow</button>
   <label class="clip-space-control" title="Adjust the vertical space available for video clips">Spacing <input type="range" id="videoSpace" min="112" max="280" step="4" value="132" aria-label="Vertical space for video clips"><output id="videoSpaceValue">132 px</output></label>
  </div>
  <div class="grp zoomtools"><button class="sec tiny" id="zOut" title="Zoom out (-)">&minus;</button><input type="range" id="tlz" min="0" max="100" value="0" aria-label="Timeline zoom" aria-valuetext="1.0 times"><button class="sec tiny" id="zIn" title="Zoom in (+)">+</button><button class="sec tiny" id="zFit" title="Fit the whole timeline (0)">Fit</button></div>
 </div>
 <input type="file" id="imgFile" accept="image/*" multiple hidden>
 <div id="adjbar" hidden></div>
 <div id="tlNavigator"><span class="overview-title">Overview</span><div id="tlOverview" role="slider" aria-label="Timeline viewport" aria-valuemin="0" aria-valuemax="100" aria-valuenow="0" aria-disabled="true" tabindex="-1" title="Drag the highlighted window to pan the timeline. Click elsewhere to center there."><div id="overviewClips"></div><div id="overviewViewport"></div><div id="overviewPlayhead"></div></div></div>
 <div id="tlscroll" aria-label="Timeline tracks">
  <div id="tl">
   <div class="tlrow" id="tlRuler"><span class="tlname" style="cursor:default">Time</span><div class="lane" id="laneR" role="slider" aria-label="Playhead position" aria-valuemin="0" aria-valuemax="0" aria-valuenow="0" tabindex="-1"><div id="rulerTicks" aria-hidden="true"></div><div id="hlMarkers"></div><div id="rulerHead" hidden></div></div></div>
   <div class="trk" id="trk_video" data-trk="video">
   <div id="videoLanes"><div class="tlrow"><span class="tlname" style="cursor:default" title="Drag clips anywhere in this area. Higher clips take priority during overlaps."><span class="track-title">Video</span></span><div class="lane" id="laneV"></div></div></div>
   <div class="tlrow" id="rowSlow" style="display:none"><span class="tlname" style="cursor:default" title="Slow motion: the video is slowed only where a bar sits"><span class="track-title">Slow motion</span></span><div class="lane" id="laneS"></div></div>
    <div class="tlrow" id="rowCinema" style="display:none"><span class="tlname" title="Cinematic bars: drag the purple effect, or its ends, to control when bars move"><span class="track-title">Cinematic bars</span></span><div class="lane" id="laneCinema"></div></div>
    </div>
    <div class="trk" id="trk_audio" data-trk="audio"><div id="musRows"></div></div>
   <div class="trk" id="trk_text" data-trk="text"><div class="tlrow" id="rowLy"><span class="tlname" style="cursor:default" title="Your lyric lines: drag to move, drag the ends to change their timing, click to jump"><span class="track-title">Lyrics</span></span><div class="lane" id="laneL"></div></div></div>
   <div class="trk" id="trk_image" data-trk="image"><div id="laneImgs"></div></div>
   <div class="trk" id="trk_adjust" data-trk="adjust"><div class="tlrow" id="rowAdj" style="display:none"><span class="tlname" style="cursor:default" title="Adjustments: colour, hue and blur over the picture, only where a bar sits"><span class="track-title">Adjustments</span></span><div class="lane" id="laneAdj"></div></div></div>
   <div id="snapGuide" class="tl-marker" hidden></div>
   <div id="ph" class="tl-marker" hidden></div>
  </div>
 </div>
</section>

</div>

<div id="commandPalette" role="dialog" aria-modal="true" aria-label="Search actions" hidden>
 <div class="command-sheet">
  <div class="command-search"><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="10.5" cy="10.5" r="6.5"/><path d="m16 16 5 5"/></svg><input id="commandInput" type="text" autocomplete="off" spellcheck="false" placeholder="Search tools, panels, and actions…" aria-label="Search commands"><kbd>Esc</kbd></div>
  <div class="command-results" id="commandResults" role="listbox" aria-label="Available actions"></div>
  <div class="command-foot"><kbd>↑</kbd><kbd>↓</kbd> Navigate <kbd>↵</kbd> Run <span class="cfootright">Sl-Envy · Command menu</span></div>
 </div>
</div>
<div id="kbmodal" hidden><div class="box"><h3>Keyboard shortcuts</h3><table>
 <tr><td><kbd>Space</kbd></td><td>Play / pause</td></tr>
 <tr><td><kbd>&larr;</kbd> <kbd>&rarr;</kbd></td><td>Step 0.1 s (hold <kbd>Shift</kbd> for 1 s)</td></tr>
 <tr><td><kbd>Home</kbd> <kbd>End</kbd></td><td>Jump to start / end</td></tr>
 <tr><td><kbd>S</kbd></td><td>Split clip at playhead</td></tr>
 <tr><td><kbd>D</kbd> / <kbd>Del</kbd></td><td>Delete / restore clip under playhead (<kbd>Del</kbd> deletes the selected lines when some are selected)</td></tr>
 <tr><td><kbd>Ctrl</kbd> + <kbd>Z</kbd></td><td>Undo the last change (any edit)</td></tr>
 <tr><td><kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>Z</kbd> / <kbd>Ctrl</kbd> + <kbd>Y</kbd></td><td>Redo</td></tr>
 <tr><td><kbd>Click</kbd> a line bar</td><td>Select it (<kbd>Ctrl</kbd> adds, <kbd>Shift</kbd> selects a range; double-click edits the text)</td></tr>
 <tr><td><kbd>Esc</kbd></td><td>Clear the line selection</td></tr>
 <tr><td><kbd>+</kbd> <kbd>-</kbd> <kbd>0</kbd></td><td>Zoom the timeline in / out / fit</td></tr>
 <tr><td><kbd>Ctrl</kbd> + scroll</td><td>Zoom at the pointer</td></tr>
 <tr><td><kbd>Shift</kbd> + scroll</td><td>Pan the zoomed timeline</td></tr>
 <tr><td><kbd>Alt</kbd> + drag</td><td>Temporarily bypass snapping</td></tr>
 <tr><td><kbd>Alt</kbd> + scroll</td><td>Taller / shorter tracks</td></tr>
 <tr><td><kbd>Ctrl</kbd> + <kbd>K</kbd></td><td>Search actions, including Auto-find highlights</td></tr>
 <tr><td><kbd>?</kbd></td><td>This help</td></tr>
 <tr><td><kbd>Esc</kbd></td><td>Close dialogs</td></tr>
 </table><div class="btnrow"><button class="sec tiny" id="kbClose">Close</button></div></div></div>
<dialog id="exportReview" aria-labelledby="exportReviewTitle">
 <h2 id="exportReviewTitle">Export preview</h2>
 <video id="exportReviewVideo" controls playsinline></video>
 <div class="row"><a id="exportReviewSave" class="sec" role="button">Save this MP4</a><button class="sec" id="exportReviewClose" type="button">Close</button></div>
</dialog>
<div id="qedit" hidden></div>
<div id="idlebar" hidden></div>
<div id="toast" hidden></div>
<div id="mmenu" hidden></div>
<script>
const $=id=>document.getElementById(id);
/* Lite Mode is a preview-only feature of the ORIGINAL Sl-Envy editor. No source FPS cap. */
const LITE={enabled:false,proxy:true,blur:true,neon:true,timeline:true,ambient:true};
try{
 const saved=JSON.parse(localStorage.getItem('slEnvyLitePrefsV1')||'null');
 if(saved&&typeof saved==='object')for(const k of Object.keys(LITE))if(typeof saved[k]==='boolean')LITE[k]=saved[k];
}catch(_e){}
const liteActive=k=>LITE.enabled&&LITE[k];
function syncLiteUI(rebuild=false){
 $('liteMode').checked=LITE.enabled;
 for(const k of ['proxy','blur','neon','timeline','ambient']){
  const input=$('lite'+k[0].toUpperCase()+k.slice(1));
  input.checked=LITE[k];input.disabled=!LITE.enabled;
 }
 $('perfOptions').classList.toggle('lite-off',!LITE.enabled);
 document.body.classList.toggle('lite-mode',LITE.enabled);
 document.body.classList.toggle('lite-ambient',liteActive('ambient'));
 try{localStorage.setItem('slEnvyLitePrefsV1',JSON.stringify(LITE))}catch(_e){}
 window.dispatchEvent(new Event('sl-lite-change'));
 if(rebuild&&typeof VS!=='undefined'&&typeof requestProxyFor==='function')VS.forEach(requestProxyFor);
}
$('liteMode').addEventListener('change',e=>{LITE.enabled=e.target.checked;syncLiteUI(true)});
for(const k of ['proxy','blur','neon','timeline','ambient']){
 $('lite'+k[0].toUpperCase()+k.slice(1)).addEventListener('change',e=>{LITE[k]=e.target.checked;syncLiteUI(k==='proxy')});
}
syncLiteUI();

/* Lightweight preview FPS display. This reports displayed frames rather than
   claiming 140fps on a 60Hz display, and never forces an output frame rate. */
const frameMeter={el:null,request:0,start:0,frames:0};
function syncPreviewFps(){
 const v=PV.el,out=$('pvFrameRate');
 if(v===frameMeter.el)return;
 if(frameMeter.el&&frameMeter.request&&frameMeter.el.cancelVideoFrameCallback){
  try{frameMeter.el.cancelVideoFrameCallback(frameMeter.request)}catch(_e){}
 }
 frameMeter.el=v;frameMeter.request=0;frameMeter.start=0;frameMeter.frames=0;
 if(!out)return;
 out.textContent=v?'measuring…':'— fps';
 if(!v)return;
 if(typeof v.requestVideoFrameCallback!=='function'){
  out.textContent='native';return;
 }
 const onFrame=(now,metadata)=>{
  if(v!==frameMeter.el)return;
  frameMeter.request=0;
  if(!v.paused){
   if(!frameMeter.start)frameMeter.start=now;
   frameMeter.frames++;
   const seconds=(now-frameMeter.start)/1000;
   if(seconds>=1){
    const fps=frameMeter.frames/seconds;
    out.textContent=Math.round(fps)+' fps';
    frameMeter.frames=0;frameMeter.start=now;
   }
  }else{frameMeter.start=0;frameMeter.frames=0}
  frameMeter.request=v.requestVideoFrameCallback(onFrame);
 };
 frameMeter.request=v.requestVideoFrameCallback(onFrame);
}
/* ---------- the video player: several clips (and empty space) play as ONE timeline ---------- */
/* Every video file has its own <video> element. PV behaves like a single video element whose time is the
   TIMELINE time (currentTime, duration, paused, play(), pause() ...), so the rest of the editor does not
   care how many clips there are. Empty space plays as black picture and silence. */
const VS=[];                 /* loaded videos: {id,name,file,url,dur,w,h,el,hasAudio,probed,color} */
let slows=[],slUid=0,selSlow=-1;   /* slow-motion bars on the timeline: {uid,start,end,speed} */
let pScale=1;try{const x=parseFloat(localStorage.getItem('lyricsStudioPrev3'));if(x>=0.4&&x<=1)pScale=x}catch(e){}
let endAtAudio=true;
let vItems=[],vUid=0;        /* video clips: {uid,vid,a,b,at,track,del}; track is the clip's vertical position */
const itLen=i=>i.b-i.a,itEnd=i=>i.at+i.b-i.a;
const videoTrack=i=>Math.max(0,Math.min(7,+i.track||0));
const VIDEO_BAR_HEIGHT=56;
let videoLaneHeight=132;try{const x=+localStorage.getItem('lyricsStudioVideoSpace');if(x>=112&&x<=280)videoLaneHeight=x}catch(e){}
const topVideoAt=t=>vItems.reduce((best,i)=>t>=i.at-1e-6&&t<itEnd(i)-1e-6&&(!best||videoTrack(i)<videoTrack(best)||videoTrack(i)===videoTrack(best)&&(i.at>best.at||i.at===best.at&&i.uid>best.uid))?i:best,null);
function visibleCutRanges(){
 const points=[...new Set(vItems.flatMap(i=>[i.at,itEnd(i)]))].sort((a,b)=>a-b),ranges=[];
 for(let i=0;i<points.length-1;i++){
  const a=points[i],b=points[i+1],top=topVideoAt((a+b)/2);
  if(top&&top.del){const prev=ranges[ranges.length-1];if(prev&&Math.abs(prev.b-a)<1e-6)prev.b=b;else ranges.push({a,b})}
 }
 return ranges;
}
/* fades: seconds at the start / end of a clip or song (never longer than the clip together) */
const fadeOf=(x,len)=>{const a=Math.max(0,Math.min(+x.fi||0,len)),b=Math.max(0,Math.min(+x.fo||0,len-a));return[a,b]};
const itFade=i=>fadeOf(i,itLen(i));
const trLen=T=>(T.trimE===null?T.dur:T.trimE)-T.trimS;
const trFade=T=>fadeOf(T,Math.max(0,trLen(T)));
const rnd2=x=>Math.round(x*100)/100;
function setItFade(it,k,v){const o=k==='fi'?(it.fo||0):(it.fi||0);it[k]=rnd2(Math.max(0,Math.min(v,Math.max(0,itLen(it)-o))));return it[k]}
function setTrFade(T,k,v){const o=k==='fi'?(T.fo||0):(T.fi||0);T[k]=rnd2(Math.max(0,Math.min(v,Math.max(0,trLen(T)-o))));return T[k]}
const vsOf=id=>VS.find(x=>x.id===id);
function syncPreviewEmpty(){
 const hasTimelineVideo=vItems.some(it=>!!vsOf(it.vid));
 const empty=$('empty');
 if(empty&&empty.hidden!==hasTimelineVideo)empty.hidden=hasTimelineVideo;
 const hidden=hasTimelineVideo?'true':'false';
 if(empty&&empty.getAttribute('aria-hidden')!==hidden)empty.setAttribute('aria-hidden',hidden);
}
/* Slow motion works per clip: inside a bar the picture of that clip plays slower (the clip keeps its place and length on the timeline). */
function slowPieces(it){
 if(!slows.length)return[];
 const e=itEnd(it),out=[];let prev=0;
 slows.slice().sort((x,y)=>x.start-y.start).forEach(s=>{
  const a=Math.max(s.start-it.at,prev,0),b=Math.min(s.end,e)-it.at;
  if(b-a>0.1&&s.speed<0.995){out.push({a,b,k:s.speed});prev=b}});
 return out}
function srcOfLocal(it,tau){   /* time on the timeline (from the clip start) -> time in the source video (from the clip in-point) */
 const P=slowPieces(it);if(!P.length)return tau;
 let src=0,pos=0;
 for(const p of P){
  if(tau<=p.a)return src+tau-pos;
  src+=p.a-pos;pos=p.a;
  if(tau<=p.b)return src+(tau-pos)*p.k;
  src+=(p.b-p.a)*p.k;pos=p.b}
 return src+tau-pos}
function localOfSrc(it,x){
 const P=slowPieces(it);if(!P.length)return x;
 let src=0,pos=0;
 for(const p of P){
  const n=p.a-pos;
  if(x<=src+n)return pos+x-src;
  src+=n;pos=p.a;
  const m=(p.b-p.a)*p.k;
  if(x<=src+m)return pos+(x-src)/p.k;
  src+=m;pos=p.b}
 return pos+x-src}
function slowRate(it,tau){for(const p of slowPieces(it))if(tau>=p.a&&tau<p.b)return p.k;return 1}
function setRate(el,r){try{if(Math.abs(el.playbackRate-r)>0.001)el.playbackRate=r}catch(e){}}
const sortItems=()=>vItems.sort((x,y)=>x.at-y.at||videoTrack(x)-videoTrack(y));
let VFREEZE=0;               /* while a clip is dragged the timeline keeps its width, so nothing jumps under the pointer */
const vdur=()=>vItems.reduce((m,i)=>Math.max(m,itEnd(i)),0);
const musicEnd=()=>mTracks.reduce((m,T)=>{const e=+(T.trimE==null?T.dur:T.trimE),t=(+T.delta||0)+e;return Number.isFinite(t)?Math.max(m,t):m},0);
const audibleEnd=()=>(mTracks.length&&$('mmode').value!=='off'&&tkVis('audio')&&!tkMuted('audio')
 ?mTracks.reduce((m,T)=>{const e=+(T.trimE==null?T.dur:T.trimE),t=(+T.delta||0)+e;return T.vol>0&&Number.isFinite(t)?Math.max(m,t):m},0):0);
const fullDuration=()=>Math.max(vdur(),audibleEnd());
const playDuration=()=>{const e=audibleEnd();return endAtAudio&&e>0?e:fullDuration()};
const tlExt=()=>{if(VFREEZE)return VFREEZE;const end=fullDuration();return end>0?end+Math.max(3,end*0.08):0};   /* keep the full music lane visible and leave room after the timeline */
const PV=(()=>{
 const ls={};let tp=0,playing=false,p0=0,w0=0,cur=null,curUid=-1,hold=null,vol=1,muted=false;
 let lastFix=0,lastKick=0,wdT=-1,wdAt=0,fz=0,lastTickAt=0,cT=-1,cV=0;
 const nowS=()=>performance.now()/1000;
 const inval=()=>{cT=-1};      /* PERF: the clock is read dozens of times per frame; answer from a 2 ms cache */
 const fire=t=>(ls[t]||[]).slice().forEach(f=>{try{f()}catch(e){console.error(e)}});
 const at=t=>topVideoAt(t);
 const itemOf=uid=>vItems.find(i=>i.uid===uid)||null;
 function seekEl(el,t){t=Math.max(0,t);if(el._restorePosition!==undefined)el._restorePosition=t;try{if(Math.abs(el.currentTime-t)>0.001)el.currentTime=t}catch(e){}}
 function startEl(el){try{const p=el.play();if(p&&p.catch)p.catch(()=>{})}catch(e){}}
 function stopEl(el){try{if(!el.paused)el.pause()}catch(e){}}
 /* PERF PATCH: several files used to keep two live video decoders each (player + spare) for the whole session. Past a few
    clips the browser runs out of hardware decoders, falls back to slow software decoding and the timeline clock (which
    follows the video) crawls in slow motion. Now only the playing file, the next one and a short-lived spare stay loaded. */
 function wake(vs){const e=vs&&vs.el;if(e&&e._asleep){e._asleep=false;try{e.src=e.dataset.cur}catch(_){}}}
 function sleep(vs){
  const e=vs&&vs.el;
  if(e&&!e._asleep)try{e.pause();e.removeAttribute('src');e.load();e._asleep=true}catch(_){}
  if(vs&&vs.sp){killEl(vs.sp);vs.sp=null}
 }
 function killEl(e){unhookAudio(e);try{e.pause();e.removeAttribute('src');e.load();e.remove()}catch(_){}}
 let lastTrim=0;
 function trimDecoders(force=false){
  const n=nowS();if(!force&&n-lastTrim<1)return;lastTrim=n;
  VS.forEach(x=>{
   if(x.sp&&!(x===cur&&(x.sp._pw!==undefined||n-(x.sp._used||0)<12))){killEl(x.sp);x.sp=null}
   const e=x.el;
   if(e&&!e._asleep&&x!==cur&&VS.length>1&&!(x._keep&&n-x._keep<5)){
    try{e.pause();e.removeAttribute('src');e.load();e._asleep=true}catch(_){}}})}
 function showOnly(vs){VS.forEach(x=>{if(x.el)x.el.style.display=(x===vs)?'block':'none'})}
 function setCur(vs,uid){if(cur&&cur!==vs){stopEl(cur.el);sleep(cur)}cur=vs;curUid=uid;showOnly(vs);if(vs&&vs.el)vs.el.style.visibility='visible'}
 function clearCur(){if(cur){stopEl(cur.el);sleep(cur)}cur=null;curUid=-1;showOnly(null)}
 function applyAudio(){VS.forEach(x=>{if(x.el){x.el.volume=vol;x.el.muted=muted}if(x.sp){x.sp.volume=vol;x.sp.muted=muted}})}
 function ensure(vs){
  if(vs.el)return vs.el;
  const el=document.createElement('video');el.className='pv';el.playsInline=true;el.preload='auto';el.dataset.cur=vs.purl||vs.url;el.src=el.dataset.cur;
  $('stage').insertBefore(el,$('mb'));vs.el=el;applyAudio();hookAudio(el);
  return el}
 /* A second player for the same video file. Jumping to another place in a file (a cut, a trim, a re-ordered clip) makes
    the browser seek, and the picture freezes until the seek is done. So while a clip plays, this player already waits at
    the start of the next one, and at the boundary the two simply trade places. */
 function ensureSpare(vs){
  if(vs.sp)return vs.sp;
  const el=document.createElement('video');el.className='pv';el.playsInline=true;el.preload='auto';
  el.dataset.cur=vs.purl||vs.url;el.src=el.dataset.cur;el.style.display='none';el.volume=vol;el.muted=muted;
  $('stage').insertBefore(el,$('mb'));vs.sp=el;hookAudio(el);
  return el}
 function swapSpare(vs){
  const old=vs.el,nw=vs.sp;if(!old||!nw)return false;
  vs.el=nw;vs.sp=old;
  stopEl(old);old.style.display='none';old._pw=undefined;old._used=nowS();nw._pw=undefined;
  nw.style.display='block';nw.style.visibility='visible';
  return true}
 /* the time right now: the playing clip's own clock when there is one, otherwise a wall clock (empty space) */
 function clockT(){
  if(!playing)return tp;
  const n=nowS();
  if(cT>=0&&n-cT<0.002)return cV;
  cV=clockRaw(n);cT=n;return cV}
 function clockRaw(n){
  if(hold){
   const el=cur&&cur.el,it=cur?itemOf(curUid):null;
   const started=!!(el&&it&&el.readyState>=3&&!el.paused&&!el.seeking&&el.currentTime>hold.want+0.01);
   if(started||n-hold.t0>2.5){hold=null;p0=started?it.at+localOfSrc(it,el.currentTime-it.a):tp;w0=n;fz=0;return p0}
   return tp}
  const it=cur?itemOf(curUid):null;
  if(it&&cur.el){
   const el=cur.el;
   if(el.ended){p0=tp=itEnd(it);w0=n;fz=0;return p0}
   if(!el.paused&&!el.seeking&&el.readyState>=2){
    let t=it.at+localOfSrc(it,el.currentTime-it.a);
    if(t<p0&&p0-t<0.25)t=p0;      /* never run backwards: a re-played frame must not rewind the timeline (this used to look like a loop) */
    p0=t;tp=t;w0=n;fz=0;return t}      /* tp must stay fresh: a hold (seek / rebuild) shows tp, and a stale tp rewound the timeline */
   /* The picture is buffering / seeking / waiting to start. A normal player stops its clock then; the old code kept a wall
      clock running instead, so the timeline raced ahead, the page re-seeked to catch up (a seek is itself a stall) and
      the same stretch was replayed over and over. Now the clock waits for the picture. If it is really stuck for 8 s
      (broken file) the wall clock takes over so the timeline can still move on. */
   if(!el.ended&&!el.error){
    if(!fz)fz=n;
    w0=n;
    return n-fz>8?p0+(n-fz-8):p0}}
  fz=0;
  return p0+(n-w0)}
 function showFrame(t){
  let it=at(t);const end=vdur(),total=playDuration();
  if(!it&&vItems.length&&t>=end-1e-6&&total<=end+1e-6){it=vItems.reduce((m,i)=>itEnd(i)>itEnd(m)?i:m,vItems[0]);t=itEnd(it)-0.04}
  if(!it){clearCur();trimDecoders(true);return}
  const vs=vsOf(it.vid);if(!vs||!vs.el){clearCur();trimDecoders(true);return}
  wake(vs);
  setCur(vs,it.uid);seekEl(vs.el,it.a+srcOfLocal(it,t-it.at));stopEl(vs.el);trimDecoders(true)}
 function activate(it,t){
  const vs=vsOf(it.vid);if(!vs||!vs.el){clearCur();return}
  wake(vs);
  const want=it.a+srcOfLocal(it,t-it.at),el=vs.el;
  setRate(el,slowRate(it,t-it.at));
  if(cur!==vs){
   // Start a prepared clip at its first frame; a late UI tick must not discard its decoded buffer.
   const prepared=el.readyState>=2&&!el.seeking&&Math.abs(el.currentTime-it.a)<0.05&&t-it.at>=0&&t-it.at<0.25;
   setCur(vs,it.uid);if(!prepared&&Math.abs(el.currentTime-want)>0.04)seekEl(el,want);
   startEl(el);hold={want:prepared?el.currentTime:want,t0:nowS()};tp=prepared?it.at:t;lastFix=nowS();return}
  const changed=curUid!==it.uid;      /* a new clip just began (a cut, a trim edge or a clip that was moved) */
  curUid=it.uid;
  if(!hold){
   if(Math.abs(el.currentTime-want)>(changed?0.04:0.35)){
    /* re-sync at most once a second (a busy page used to re-seek on every tick, so the video never got to play),
       but always right at a clip boundary */
    if(changed||nowS()-lastFix>1){
     lastFix=nowS();
     const sp=vs.sp;
     if(sp&&sp._pw!==undefined&&sp.readyState>=2&&!sp.seeking&&Math.abs(sp.currentTime-it.a)<0.05&&t-it.at>=0&&t-it.at<0.25&&swapSpare(vs)){
      const e2=vs.el;setRate(e2,slowRate(it,t-it.at));startEl(e2);hold={want:e2.currentTime,t0:nowS()};tp=it.at;return}
     seekEl(el,want);startEl(el);hold={want,t0:nowS()};tp=t}
    return}
   if(el.paused&&nowS()-lastKick>0.25){lastKick=nowS();startEl(el)}}}
/* a video element that got stuck (decoder hiccup after many seeks): throw it away and make a fresh one */
 function rebuild(vs,want,t){
  if(!vs||!vs.el)return;
  if(t!==undefined&&isFinite(t))tp=t;
  killEl(vs.el);
  vs.el=null;const el=ensure(vs);
  el.addEventListener('loadedmetadata',()=>{seekEl(el,want);if(playing&&cur===vs)startEl(el)},{once:true});
  if(cur===vs){showOnly(vs);el.style.visibility='visible'}
  hold={want,t0:nowS()};lastFix=nowS()}
 /* get the next clip ready a moment before it starts, so the cut between two videos is quick */
 function prime(t){
  const points=[...new Set(vItems.flatMap(i=>[i.at,itEnd(i)]).filter(x=>x>t+1e-6))].sort((a,b)=>a-b);
  let n=null,when=0;
  for(const point of points){const next=topVideoAt(point+0.001);if(next&&!next.del&&next.uid!==curUid){n=next;when=point;break}}
  if(!n||when-t>=4)return;
  const want=n.a+srcOfLocal(n,Math.max(0,when-n.at));
  const vs=vsOf(n.vid);if(!vs||!vs.el)return;
  if(vs!==cur){vs._keep=nowS();wake(vs);stopEl(vs.el);if(Math.abs(vs.el.currentTime-want)>0.05)seekEl(vs.el,want);return}
  const cit=itemOf(curUid);if(!cit)return;
  const endSrc=cit.a+srcOfLocal(cit,Math.max(0,when-cit.at));
  if(n.vid===cit.vid&&Math.abs(endSrc-want)<0.05)return;      /* the next clip simply continues the same footage: nothing to prepare */
  const sp=ensureSpare(vs);
  sp._used=nowS();
  if(sp._pw!==want){sp._pw=want;seekEl(sp,want);stopEl(sp)}}
 function finish(){
  const end=playDuration();tp=end;playing=false;hold=null;inval();
  VS.forEach(x=>{if(x.el)stopEl(x.el)});showFrame(end);fire('pause')}
 function tick(){tickAt()}
 function tickAt(f){      /* f: a time to jump to (a seek while playing); otherwise the clock decides */
  if(!playing)return;
  lastTickAt=nowS();
  let t=f===undefined?clockT():f;const end=playDuration();
  for(let g=0;g<=vItems.length;g++){      /* jump over clips that are cut out */
   const it=at(t);
   if(it&&it.del){t=itEnd(it);tp=t;p0=t;w0=nowS();hold=null;continue}
   break}
  if(t>=end-0.001){finish();return}
  const it=at(t);
  if(!it){if(cur)clearCur();tp=t;p0=t;w0=nowS();fz=0;wdT=-1}
  else{
   activate(it,t);
   /* watchdog: the picture has been inside a clip for 4 s (15 s if it is merely slow) without moving on, so rebuild it */
   if(Math.abs(t-wdT)>0.05){wdT=t;wdAt=nowS()}
   else{
    const e=cur&&cur.el,alive=!!(e&&!e.paused&&!e.seeking&&e.readyState>=2&&!e.error);      /* slow decoding is not a dead player */
    if(nowS()-wdAt>(alive?15:4)){wdAt=nowS();rebuild(vsOf(it.vid),it.a+srcOfLocal(it,t-it.at),t)}}}
  if(cur)cur._keep=nowS();
  prime(t);trimDecoders();inval()}
 function seekTo(x){
  const end=playDuration();tp=Math.max(0,Math.min(isFinite(x)?x:0,end));
  p0=tp;w0=nowS();hold=null;fz=0;inval();
  /* A seek while playing used to be dropped: the next clock reading came from the old, still-playing element and simply
     overrode it, so clicking the timeline / dragging the slider / arrow keys did nothing until you paused first.
     Now the new time is authoritative and counts as a fresh clip start (so the picture really moves there). */
  if(playing){wdT=-1;curUid=-1;tickAt(tp)}else showFrame(tp);
  fire('seeked')}
 function play(){
  if(!vItems.length||playing)return Promise.resolve();
  if(tp>=playDuration()-0.02)tp=0;
  playing=true;p0=tp;w0=nowS();hold=null;wdT=-1;fz=0;inval();
  fire('play');tick();return Promise.resolve()}
 function pause(){
  if(!playing)return;
  tp=clockT();playing=false;hold=null;inval();
  VS.forEach(x=>{if(x.el)stopEl(x.el)});fire('pause')}
 const lead=()=>vItems.length?vsOf(vItems[0].vid):VS[0];
 return{
  ensure,tick,play,pause,
  get tickAge(){return nowS()-lastTickAt},
  get currentTime(){return clockT()},set currentTime(x){seekTo(x)},
  get duration(){return playDuration()},
  get paused(){return !playing},
  get ended(){return !playing&&playDuration()>0&&tp>=playDuration()-0.02},
  get clipId(){return curUid},
  get seeking(){return !!(cur&&cur.el&&cur.el.seeking)},
  get videoWidth(){const x=lead();return x?x.w:0},
  get videoHeight(){const x=lead();return x?x.h:0},
  get readyState(){return cur&&cur.el?cur.el.readyState:0},
  get el(){return cur&&cur.el?cur.el:null},      /* the picture that is on screen right now (null in empty space) */
  get volume(){return vol},set volume(x){vol=x;applyAudio()},
  get muted(){return muted},set muted(x){muted=!!x;applyAudio()},
  style:{set visibility(x){if(cur&&cur.el)cur.el.style.visibility=x},get visibility(){return cur&&cur.el?cur.el.style.visibility:''}},
  refresh(){if(!playing)showFrame(tp);else tick()},   /* after the clips were edited */
  reset(){playing=false;hold=null;tp=0;p0=0;inval();VS.forEach(x=>{if(x.el)stopEl(x.el)});clearCur()},
  addEventListener(t,f){(ls[t]=ls[t]||[]).push(f)}}
})();
setInterval(()=>{try{if(PV.tickAge>0.25)PV.tick()}catch(e){}},200);   /* keeps playing (and moving on to the next clip) while the tab is in the background */
const GFONTS=__GFONTLIST__;
const FONTS=['Arial','Segoe UI','Calibri','Verdana','Tahoma','Trebuchet MS','Georgia','Times New Roman','Impact','Comic Sans MS','Courier New','Arial Black','Bahnschrift'].concat(GFONTS);
const DEF={font:'Arial',size:6,bold:true,italic:false,upper:false,color:'#ffffff',opacity:100,
 outlineOn:true,outline:2,outlineColor:'#000000',outlineOpacity:100,shadow:0,shadowOpacity:60,fill:100,glow:0,glowColor:'#a855f7',glowOpacity:75,gint:60,tblur:0,box:false,boxColor:'#000000',boxOpacity:50,boxPad:1.2,boxFull:false,boxWidth:100,boxHeight:100,
 lsat:100,lcon:100,lbright:0,ltint:'#a855f7',ltintAmt:0,lhue:0,lneon:0,lneonColor:'#a78bfa',lneonSize:8,lneonThresh:55,lneonLocal:0,ledge:0,ledgeColor:'#a78bfa',ledgeSize:6,ledgeSens:60,ledgeKeep:70,anim:'none',animOrder:'seq',animSpan:60,animFade:250,animOut:false,
 vpos:'bottom',hpos:'center',lineLayout:'normal',margin:6,posX:null,posY:null,fade:150,pop:0,offset:0,
 vblur:0,mbAngle:0,mbMode:'fast',hfrFps:'144',mbSamples:6,bright:0,contrast:100,sat:100,boost:0,
 cTemp:0,cTint:0,cHue:0,cGamma:100,cGray:0,cSepia:0,cInvert:0,vig:0,grain:0,sharp:0,rgbs:0,lbox:0,lboxAnim:'static',lboxIn:1.5,lboxOut:1.5,lboxStart:0,lboxEnd:0,tZoom:100,tRot:0,tFill:true,tFlipH:false,tFlipV:false,
 post:0,duoOn:false,duoDark:'#1a0b3d',duoLight:'#f0abfc',flick:0,shake:0,shakeSpd:50,pix:0,edge:false};
/* Each section header names the tab it lives in: ['_', title, 'head', tab]. */
const SPEC=[
 ['_','Text','head','Text'],
 ['font','Font','select',FONTS],
 ['size','Size (% of video height)','range',[2,30,0.5]],
 ['bold','Bold','check'],['italic','Italic','check'],['upper','UPPERCASE','check'],
 ['color','Text color','color'],['opacity','Text opacity %','range',[0,100,5]],
 ['fill','Letter fill % (low = see-through)','range',[0,100,5]],['tblur','Text blur','range',[0,6,0.5]],
 ['_','Outline','head','Text'],
 ['outlineOn','Show outline','check'],['outline','Outline width','range',[0,8,0.5]],['outlineColor','Outline color','color'],['outlineOpacity','Outline opacity %','range',[0,100,5]],
 ['_','Shadow','head','Text'],
 ['shadow','Shadow size','range',[0,8,0.5]],['shadowOpacity','Shadow opacity %','range',[0,100,5]],
 ['_','Glow','head','Glow & glass'],
 ['gint','Glow and neon intensity % (lower it if busy backgrounds look too bright)','range',[0,100,5]],
 ['glow','Glow size','range',[0,20,1]],['glowColor','Glow color','color'],['glowOpacity','Glow opacity %','range',[0,100,5]],
 ['_','Behind the letters','head','Glow & glass'],
 ['_','Only shows when the letters are see-through (lower "Letter fill %" or "Text opacity %" on the Text tab). It changes the video seen through the letters, nothing else.','note'],
 ['ltint','Tint color','color'],['ltintAmt','Tint strength %','range',[0,100,5]],
 ['lhue','Hue shift (degrees)','range',[-180,180,5]],
 ['lsat','Saturation %','range',[0,300,5]],['lcon','Contrast %','range',[50,200,5]],
 ['lbright','Brightness','range',[-50,50,1]],
 ['_','Neon glow inside the letters','head','Glow & glass'],
 ['_','The bright parts of the video inside the letters glow in the neon color. Pick a color, then raise the strength. Lower "picks up brighter than" to make more of the picture glow. If a smoke or other large bright area turns the whole word into a solid glow, raise "ignore big bright areas".','note'],
 ['lneon','Neon strength','range',[0,100,5]],['lneonColor','Neon color','color'],
 ['lneonSize','Neon spread','range',[1,40,1]],['lneonThresh','Picks up brighter than %','range',[5,95,5]],
 ['lneonLocal','Ignore big bright areas (smoke, sky) %','range',[0,100,5]],
 ['_','Neon lines from the picture','head','Glow & glass'],
 ['_','Finds the edges of everything in the video behind the letters (building outlines, floor lines, props) and turns them into glowing neon lines.','note'],
 ['ledge','Neon line strength','range',[0,100,5]],['ledgeColor','Line color','color'],
 ['ledgeSize','Line glow spread','range',[1,30,1]],['ledgeSens','Detail (more = more lines)','range',[5,100,5]],
 ['ledgeKeep','Video brightness behind the lines %','range',[0,100,5]],
 ['_','Background box','head','Glow & glass'],
 ['_','Use a white/colored background behind lyrics. Choose a compact card or a larger panel. The settings affect both preview and export.','note'],
 ['box','Background card around the text','check'],['boxFull','Larger adjustable background panel','check'],
 ['boxColor','Background color','color'],['boxOpacity','Background opacity %','range',[0,100,5]],
 ['boxPad','Card padding (% of video height)','range',[0.5,8,0.5]],
 ['boxWidth','Panel width (% of frame)','range',[20,100,5]],['boxHeight','Panel height (% of frame)','range',[10,100,5]],
 ['_','Position and timing','head','Layout'],
 ['vpos','Vertical','select',[['bottom','Bottom'],['middle','Middle'],['top','Top']]],
 ['hpos','Horizontal','select',[['left','Left'],['center','Center'],['right','Right']]],
 ['lineLayout','Lyric rows','select',[['normal','Original layout'],['stack3','Three evenly spaced rows'],['stack2','Two evenly spaced rows'],['single','Single row']]],
 ['margin','Edge margin %','range',[0,20,1]],['fade','Fade in/out (ms)','range',[0,1000,50]],
 ['offset','Timing offset (seconds)','number',[-60,60,0.1]],
 ['_','Letter / word animation','head','Layout'],
 ['anim','Animate each','select',[['none','Whole line (off)'],['letter','Letter by letter'],['word','Word by word']]],
 ['animOrder','Reveal order','select',[['seq','Left to right'],['random','Scrambled (random)']]],
 ['animSpan','Reveal time (% of the line)','range',[10,100,5]],
 ['animFade','Fade time per letter / word (ms)','range',[50,1000,25]],
 ['animOut','Fade out the same way','check'],
 ['_','Cinematic bars','head','Video FX'],
 ['_','Position a cinematic-bar effect on the timeline, then drag its ends to choose where it starts and finishes. Slide out runs at the END of that marked range, not the end of your entire video.','note'],
 ['lbox','Bar height (top and bottom, % of video)','range',[0,30,1]],
 ['lboxAnim','Bar movement','select', [['static','Static bars (no motion)'],['in','Enter: top moves DOWN / bottom moves UP'],['out','Exit: top moves UP / bottom moves DOWN'],['inout','Enter, hold, then exit']]],
 ['lboxIn','Enter duration (seconds)','range',[0.25,6,0.25]],
 ['lboxOut','Exit duration (seconds)','range',[0.25,6,0.25]],
 ['lboxStart','Effect start (seconds)','number',[0,36000,0.1]],
 ['lboxEnd','Effect end (seconds; 0 = whole video)','number',[0,36000,0.1]],
 ['_','Basic video adjustments','head','Video FX'],
 ['vblur','Video blur (soft focus)','range',[0,20,0.5]],
 ['sat','Saturation %','range',[0,300,5]],['boost','Color boost','range',[0,100,5]],
 ['bright','Brightness','range',[-50,50,1]],['contrast','Contrast %','range',[50,200,5]],
 ['_','Motion blur trails','head','Video FX'],
 ['mbAngle','Motion blur strength (0 = off, 90 = light, 180 = noticeable, 360+ = strong)','range',[0,1080,15]],
 ['mbMode','Quality','select',[['fast','Fast (short shutter blend)'],['smooth','Smooth (longer shutter, no invented frames)'],['hfr','High frame rate look (adds in-between frames, little blur)']]],
 ['hfrFps','Target frame rate (High frame rate look only; the file is saved at this rate)','select',[['60','60 fps'],['90','90 fps'],['120','120 fps'],['144','144 fps']]],
 ['mbSamples','Blur history frames (used in preview and export)','range',[2,12,1]],
 ['_','Color grading','head','Video FX'],
 ['_','Tune the look of the video itself. These change the whole picture (not the lyrics) and are in the export too.','note'],
 ['cTemp','Temperature (blue - orange)','range',[-100,100,5]],['cTint','Tint (green - magenta)','range',[-100,100,5]],
 ['cHue','Hue shift (degrees)','range',[-180,180,5]],['cGamma','Gamma (midtones) %','range',[40,250,5]],
 ['_','Color styles','head','Video FX'],
 ['cGray','Black & white %','range',[0,100,5]],['cSepia','Sepia (warm vintage) %','range',[0,100,5]],['cInvert','Invert colors %','range',[0,100,5]],
 ['_','Film look','head','Video FX'],
 ['_','Sharpen and RGB split show only in the export. The preview shows the others (grain is a still texture here but moves in the export).','note'],
 ['vig','Vignette (dark edges)','range',[0,100,5]],['grain','Film grain','range',[0,100,5]],
 ['sharp','Sharpen','range',[0,100,5]],['rgbs','RGB split (colored edges)','range',[0,20,1]],
 ['_','Frame','head','Video FX'],
 ['tZoom','Zoom %','range',[100,300,5]],['tRot','Rotate (degrees)','range',[-45,45,1]],
 ['tFill','Zoom in to hide the corners when rotated','check'],
 ['tFlipH','Flip horizontally','check'],['tFlipV','Flip vertically','check'],
 ['_','Stylize','head','Video FX'],
 ['_','Posterize and Duotone show in the preview. Pixelate and Edge outline show only in the export.','note'],
 ['post','Posterize (color levels, 0 = off)','range',[0,16,1]],
 ['duoOn','Duotone (two-color grade)','check'],['duoDark','Duotone: shadows','color'],['duoLight','Duotone: highlights','color'],
 ['pix','Pixelate (block size)','range',[0,60,1]],
 ['edge','Edge outline (sketch / neon lines)','check'],
 ['_','Motion','head','Motion'],
 ['_','Both are the same in the preview and the export.','note'],
 ['flick','Flicker (old projector / strobe) %','range',[0,100,5]],
 ['shake','Camera shake','range',[0,10,1]],['shakeSpd','Shake speed','range',[10,100,5]],
];
const PRESETS={
 // Essentials: clear text that leaves gameplay readable.
 'Clean white':{},
 'Bookish verse':{lineLayout:'normal',font:'Georgia',bold:false,italic:true,size:6.6,color:'#fff3da',outline:.8,shadow:2,margin:12,fade:220},
 'Two-line verse':{lineLayout:'stack2',font:'Trebuchet MS',bold:false,size:6.4,hpos:'left',margin:10,outline:1.2,shadow:1,fade:150},
 'Chorus headline':{lineLayout:'stack2',font:'Arial Black',upper:true,size:12,color:'#fff5d0',outline:2.8,outlineColor:'#301635',vpos:'middle',fade:100},
 'Tape transcript':{lineLayout:'normal',font:'Courier New',bold:true,size:5.7,hpos:'left',margin:9,box:true,boxColor:'#15181e',boxOpacity:86,boxPad:1.3,anim:'word',animSpan:35,animFade:90},
 'Midnight refrain':{lineLayout:'normal',font:'Georgia',bold:true,size:8,color:'#d8f1ff',glow:6,glowColor:'#417ebb',outline:1.2,outlineColor:'#132537',vpos:'middle',fade:250},
 'Closing credit':{lineLayout:'single',font:'Arial',bold:false,size:4.8,color:'#faf4eb',hpos:'right',margin:9,shadow:1,outline:1,fade:400},
 'Competitive HUD':{font:'Bahnschrift',bold:true,size:5.5,color:'#f7f7fb',outline:1.8,outlineColor:'#08080c',outlineOpacity:95,shadow:1,shadowOpacity:75,glow:0,vpos:'bottom',hpos:'center',margin:6,fade:110,anim:'none'},
 'Minimal subtitle':{font:'Arial',size:5,bold:false,color:'#ffffff',opacity:100,outlineOn:true,outline:1,outlineColor:'#000000',outlineOpacity:90,shadow:0,glow:0,box:true,boxColor:'#000000',boxOpacity:54,vpos:'bottom',margin:5,fade:100,anim:'none',pop:0},
 'Dark callout':{font:'Arial Black',size:7,bold:true,color:'#ffffff',outline:0,shadow:0,glow:0,box:true,boxColor:'#090910',boxOpacity:76,vpos:'bottom',margin:8,fade:120},
 // Original white-background lyric layouts; size and opacity remain fully editable.
 'White lyric card':{font:'Bahnschrift',bold:true,size:9,color:'#101015',opacity:100,outlineOn:false,outline:0,shadow:0,glow:0,fill:100,box:true,boxFull:false,boxColor:'#ffffff',boxOpacity:96,boxPad:2.5,vpos:'middle',hpos:'center',margin:0,fade:130},
 'White lyric panel':{font:'Arial Black',bold:true,size:10,color:'#101014',opacity:100,outlineOn:false,outline:0,shadow:0,glow:0,fill:100,box:false,boxFull:true,boxColor:'#ffffff',boxOpacity:96,boxWidth:92,boxHeight:70,vpos:'middle',hpos:'center',margin:0,fade:170},
 'White stacked panel':{lineLayout:'stack3',font:'Arial Black',bold:true,size:11,color:'#12121a',opacity:100,outlineOn:false,outline:0,shadow:0,glow:0,fill:100,box:false,boxFull:true,boxColor:'#ffffff',boxOpacity:100,boxWidth:94,boxHeight:76,vpos:'middle',hpos:'center',margin:0,fade:160},
 'White full canvas':{font:'Bahnschrift',bold:true,size:10,color:'#161616',opacity:100,outlineOn:false,outline:0,shadow:0,glow:0,fill:100,box:false,boxFull:true,boxColor:'#ffffff',boxOpacity:100,boxWidth:100,boxHeight:100,vpos:'middle',hpos:'center',margin:0,fade:160},
 // Valorant highlights: readable ACE/clutch announcements and impact captions.
 'ACE / clutch':{upper:true,font:'Impact',bold:false,size:18,color:'#f8f5ff',outline:3,outlineColor:'#1b123c',outlineOpacity:100,shadow:2,glow:10,glowColor:'#9b78ff',glowOpacity:80,pop:28,fade:95,vpos:'middle',margin:0},
 'One-tap impact':{upper:true,font:'Impact',bold:false,size:16,color:'#ffffff',outline:3,outlineColor:'#13131b',outlineOpacity:100,shadow:3,shadowOpacity:85,glow:2,glowColor:'#ffffff',pop:32,fade:80,vpos:'middle',margin:0,contrast:116,sharp:22},
 'Killfeed tag':{upper:true,font:'Arial Black',bold:true,size:6,color:'#eeeeff',outline:2,outlineColor:'#11111a',glow:3,glowColor:'#b7a0ff',vpos:'top',hpos:'right',margin:6,fade:100,anim:'none'},
 'Radiant gold':{upper:true,font:'Bahnschrift',bold:true,size:13,color:'#ffeab0',outline:2.5,outlineColor:'#4b3210',shadow:2,glow:9,glowColor:'#e6af47',glowOpacity:72,pop:18,vpos:'middle',margin:0,fade:120},
 'Red impact':{upper:true,font:'Impact',bold:false,size:15,color:'#fff9f9',outline:3,outlineColor:'#470e20',shadow:1.5,glow:10,glowColor:'#ed4565',glowOpacity:76,pop:24,fade:105,vpos:'middle',margin:0},
 // Montage visual treatments: deliberately different looks, not color copies.
 'Purple glow':{upper:true,font:'Impact',bold:false,size:14,color:'#ede5ff',fill:26,outline:2.5,outlineColor:'#9172e1',shadow:0,glow:12,glowColor:'#9f7dff',vpos:'middle',margin:0,fade:180},
 'Neon glass':{upper:true,font:'Impact',bold:false,size:22,color:'#ffffff',fill:0,outline:1.6,outlineColor:'#e5deff',outlineOpacity:70,shadow:0,glow:5,glowColor:'#a78bfa',vpos:'middle',margin:0,fade:150,ltint:'#8b5cf6',ltintAmt:28,lsat:175,lcon:135,lbright:-5,lneon:58,lneonColor:'#a78bfa',lneonSize:7,lneonThresh:55,lneonLocal:85,ledge:46,ledgeColor:'#c4b5fd',ledgeSize:4,ledgeSens:60,ledgeKeep:75},
 'Three-row ACE':{lineLayout:'stack3',upper:true,font:'Impact',bold:false,size:13,color:'#ffffff',outline:3,outlineColor:'#100c1d',glow:6,glowColor:'#a78bfa',glowOpacity:68,vpos:'middle',hpos:'center',margin:0,fade:100},
 'Three-row clean':{lineLayout:'stack3',font:'Bahnschrift',bold:true,size:9.5,color:'#ffffff',outline:2.5,outlineColor:'#0f0f12',glow:0,vpos:'middle',hpos:'center',margin:0,fade:120},
 'Neon word stack':{lineLayout:'stack3',upper:true,font:'Arial Black',bold:true,size:10.5,color:'#f9f4ff',outline:2.2,outlineColor:'#42326d',glow:10,glowColor:'#9d7cf4',glowOpacity:85,vpos:'middle',hpos:'center',margin:0,fade:150},
 'Two-row punch':{lineLayout:'stack2',upper:true,font:'Impact',bold:false,size:15,color:'#ffffff',outline:3,outlineColor:'#181321',glow:3,glowColor:'#a78bfa',vpos:'middle',hpos:'center',margin:0,fade:90},
 'Word reveal':{font:'Arial Black',bold:true,color:'#ffffff',outline:2.5,outlineColor:'#111827',shadow:2,shadowOpacity:70,anim:'word',animOrder:'seq',animSpan:72,animFade:135,animOut:true,fade:100,pop:10,vpos:'bottom',margin:6},
 'Scrambled reveal':{upper:true,font:'Bahnschrift',bold:true,size:12,color:'#f5f0ff',outline:2,outlineColor:'#222136',glow:5,glowColor:'#b6a3ff',anim:'letter',animOrder:'random',animSpan:52,animFade:110,animOut:false,pop:14,fade:100,vpos:'middle',margin:0},
 'Velocity grade':{font:'Bahnschrift',bold:true,size:8,color:'#ffffff',outline:2,glow:0,contrast:119,sat:112,boost:20,sharp:30,tZoom:104,fade:85,pop:12,vpos:'bottom',margin:6},
 'Impact shake':{upper:true,font:'Impact',bold:false,size:14,color:'#ffffff',outline:3,outlineColor:'#16151e',pop:26,fade:90,shake:2.3,shakeSpd:55,boost:10,contrast:111,vpos:'middle',margin:0},
 // Cinematic / alternative looks.
 'Cinematic bars':{lbox:9,vig:30,cTemp:-10,contrast:112,sat:105,font:'Bahnschrift',size:6,bold:false,vpos:'bottom',margin:13,fade:230},
 'Cold clarity':{cTemp:-20,cTint:6,contrast:119,sat:92,boost:8,sharp:26,font:'Bahnschrift',size:7,color:'#f3f6ff',outline:2,outlineColor:'#0c1530',fade:140},
 'Duotone purple':{duoOn:true,duoDark:'#110b20',duoLight:'#bda8fa',contrast:114,font:'Bahnschrift',bold:true,outline:2.5,glow:0},
 'Vintage film':{cSepia:40,vig:43,grain:32,cGamma:94,contrast:109,sat:87,cTemp:12,font:'Georgia',bold:false,fade:250},
 'VHS flicker':{flick:14,grain:28,vig:25,rgbs:3,sat:88,contrast:109,font:'Arial Black',upper:true,outline:2,fade:100},
 'Soft dreamy':{font:'Trebuchet MS',bold:true,color:'#f9f4ff',opacity:88,outline:0,shadow:1,glow:6,glowColor:'#b5a0ff',glowOpacity:50,vblur:1.5,sat:122,boost:10,fade:440},
 // Distinct Valorant montage looks: each is a usable combination of existing controls.
 'Clean beat captions':{font:'Montserrat',bold:true,size:9,color:'#ffffff',outline:2.3,outlineColor:'#101014',glow:0,fade:90,anim:'word',animOrder:'seq',animSpan:64,animFade:90,vpos:'middle',hpos:'center',margin:0},
 'Bold vertical stack':{lineLayout:'stack3',font:'Anton',bold:true,upper:true,size:10.5,color:'#ffffff',outline:2,outlineColor:'#13111e',glow:2,glowColor:'#d4c6ff',fade:130,vpos:'middle',hpos:'center',margin:0},
 'Minimal lower third':{font:'Bahnschrift',bold:true,size:6.5,color:'#f4f4f8',outline:1.7,outlineColor:'#13131a',glow:0,fade:145,vpos:'bottom',hpos:'left',margin:6},
 'White boxed emphasis':{font:'Arial Black',bold:true,upper:true,size:10.5,color:'#111111',outlineOn:false,outline:0,glow:0,box:true,boxFull:false,boxColor:'#ffffff',boxOpacity:95,boxPad:1.2,fade:110,vpos:'middle',hpos:'center',margin:0},
 'Subtle violet edge':{font:'Arial Black',bold:true,size:10,color:'#ffffff',outline:2.4,outlineColor:'#453176',glow:4,glowColor:'#9378de',glowOpacity:57,fade:140,vpos:'middle',hpos:'center',margin:0},
 'Clutch announcement':{font:'Anton',bold:true,upper:true,size:15,color:'#ffffff',outline:3.2,outlineColor:'#1b1730',glow:6,glowColor:'#9f81ff',glowOpacity:65,fade:90,vpos:'middle',hpos:'center',margin:0},
 'Fast letter reveal':{font:'Arial Black',bold:true,upper:true,size:11,color:'#ffffff',outline:2,outlineColor:'#101014',glow:2,glowColor:'#bca9ff',fade:80,anim:'letter',animOrder:'seq',animSpan:45,animFade:80,vpos:'middle',margin:0},
 'Soft glass subtitle':{font:'Bahnschrift',bold:true,size:7.5,color:'#ffffff',outline:1.8,outlineColor:'#261d37',shadow:1.0,glow:4,glowColor:'#b9a9ef',glowOpacity:45,fade:210,vpos:'bottom',hpos:'center',margin:8}
};
const PRESET_GROUPS=[
 ['Essentials',['Clean white','Competitive HUD','Minimal subtitle','Dark callout']],
 ['Verses & choruses',['Bookish verse','Two-line verse','Chorus headline','Tape transcript','Midnight refrain','Closing credit']],
 ['White lyric backgrounds',['White lyric card','White lyric panel','White stacked panel','White full canvas']],
 ['Valorant highlights',['ACE / clutch','One-tap impact','Killfeed tag','Radiant gold','Red impact']],
 ['Stacked lyric layouts',['Three-row ACE','Three-row clean','Neon word stack','Two-row punch']],
 ['Montage captions & effects',['Purple glow','Neon glass','Word reveal','Scrambled reveal','Velocity grade','Impact shake']],
 ['Cinematic & retro',['Cinematic bars','Cold clarity','Duotone purple','Vintage film','VHS flicker','Soft dreamy']],
 ['Valorant lyric staples',['Clean beat captions','Bold vertical stack','Minimal lower third','White boxed emphasis']],
 ['Montage typography',['Subtle violet edge','Clutch announcement','Fast letter reveal','Soft glass subtitle']]
];
let S=Object.assign({},DEF),cues=[],base='lyrics',vidFile=null,vidLoaded=false,activeIdx=-1,lastFx='';
/* Looks: extra text styles that single lines can use. Only these settings can differ per line
   (the see-through / glass / neon effects are shared by all lines). */
const MIX=['font','size','bold','italic','upper','color','outlineColor','outline','glowColor','vpos','hpos','margin','posX','posY','lineLayout','fade','anim','animSpan','animFade','animOut'];
let LOOKS=[],curLook=-1;
const srcOf=k=>(curLook>=0&&MIX.includes(k)&&LOOKS[curLook])?LOOKS[curLook]:S;
const pickMix=L=>{const o={};MIX.forEach(k=>{if(L&&L[k]!==undefined)o[k]=L[k]});return o};
const lookOf=c=>(c&&c.v>0)?LOOKS[c.v-1]:null;
/* a line's own settings (c.o) sit on top of its look, which sits on top of the main style */
const ovOf=c=>{if(!c)return undefined;const o=Object.assign({},pickMix(lookOf(c)),pickMix(c.o));return Object.keys(o).length?o:undefined};
const effStyle=c=>{const o=ovOf(c);return o?Object.assign({},S,o):S};
/* ---------- keyframes: ONE system for lyric text and added images ----------
   A track is a time-sorted list of {t,v,e}: t = seconds from the start of its owner (the lyric line,
   or the image bar), v = a number or '#rrggbb', e = how to travel to the NEXT key
   (linear | in | out | inout | hold). Tracks live on the owner (layer.kf, cue.kf, S.kf), so saving,
   loading and undo already cover them. The export (Python kf_val / kf_expr) uses the same maths. */
const KF=(()=>{
 const EASES=['linear','in','out','inout','hold'],ELAB={linear:'Linear',in:'Ease in',out:'Ease out',inout:'Ease in-out',hold:'Hold'};
 const num=(l,mn,mx,st,rest)=>({l,k:'num',mn,mx,st,rest}),col=(l,rest)=>({l,k:'col',rest});
 const DEFS={
  image:{
   x:num('Position X %',-20,120,0.5,L=>+L.x),y:num('Position Y %',-20,120,0.5,L=>+L.y),
   scale:num('Size (% of video width)',2,200,0.5,L=>+L.size),rot:num('Rotation (deg)',-360,360,1,L=>+L.rot||0),
   opacity:num('Opacity %',0,100,1,L=>+L.opacity),blur:num('Blur',0,40,0.5,L=>+L.blur||0),glow:num('Glow',0,30,0.5,L=>+L.glow||0)},
  text:{
   x:num('Move across (% of width)',-100,100,0.5,()=>0),y:num('Move down (% of height)',-100,100,0.5,()=>0),
   scale:num('Scale %',10,400,1,()=>100),rot:num('Rotation (deg)',-360,360,1,()=>0),opacity:num('Opacity %',0,100,1,()=>100),
   blur:num('Blur',0,20,0.5,E=>+E.tblur||0),glow:num('Glow size',0,30,0.5,E=>+E.glow||0),
   color:col('Text colour',E=>E.color),glowColor:col('Glow colour',E=>E.glowColor),
   outline:num('Outline width',0,12,0.5,E=>+E.outline||0),spacing:num('Letter spacing',-5,30,0.5,()=>0)}};
 const ease=(e,u)=>{if(u<=0)return 0;if(u>=1)return 1;return e==='in'?u*u:e==='out'?u*(2-u):e==='inout'?u*u*(3-2*u):e==='hold'?0:u};
 const hx=h=>[1,3,5].map(i=>parseInt(h.slice(i,i+2),16));
 const mix=(kind,a,b,k)=>{if(kind==='num')return a+(b-a)*k;const x=hx(a),y=hx(b);
  return '#'+x.map((v,i)=>Math.round(v+(y[i]-v)*k).toString(16).padStart(2,'0')).join('')};
 /* value of one track at time t (holds the first / last key outside them, eases between) */
 const val=(tr,t,kind)=>{kind=kind||'num';if(t<=tr[0].t)return tr[0].v;
  for(let i=0;i<tr.length-1;i++){const a=tr[i],b=tr[i+1];if(t<b.t)return mix(kind,a.v,b.v,ease(a.e,(t-a.t)/(b.t-a.t)))}
  return tr[tr.length-1].v};
 /* {prop:value} for every animated prop of a tracks object */
 const evalTracks=(tracks,t,target)=>{const o={},d=DEFS[target];
  for(const p in tracks){const tr=tracks[p];if(tr&&tr.length&&d[p])o[p]=val(tr,t,d[p].k)}return o};
 const has=(tracks,p)=>!!(tracks&&tracks[p]&&tracks[p].length);
 /* the tracks that apply to one lyric line: its own win over the "every line" ones, property by property */
 const textTracks=c=>{const g=(typeof S==='object'&&S.kf)||{},l=(c&&c.kf)||{},o={};let n=0;
  for(const p in DEFS.text){const tr=has(l,p)?l[p]:has(g,p)?g[p]:null;if(tr){o[p]=tr;n++}}return n?o:undefined};
 const keyAt=(tr,t,eps)=>{if(!tr)return -1;let b=-1,bd=eps;tr.forEach((k,i)=>{const d=Math.abs(k.t-t);if(d<=bd){bd=d;b=i}});return b};
 const clampV=(d,v)=>d.k==='num'?Math.max(d.mn,Math.min(d.mx,+v)):v;
 /* edits: obj is the owner (layer, cue or S) */
 const setKey=(obj,p,t,v,e)=>{const kf=obj.kf||(obj.kf={}),tr=kf[p]||(kf[p]=[]);t=Math.max(0,+(+t).toFixed(3));
  let i=keyAt(tr,t,0.02);
  if(i>=0){tr[i].v=v;if(e)tr[i].e=e}
  else{tr.push({t,v,e:e||'linear'});tr.sort((a,b)=>a.t-b.t);i=tr.findIndex(k=>k.t===t&&k.v===v)}
  return i};
 /* first key of a property made after the start: also pin the old value at 0, so the change plays from where it was */
 const addKey=(obj,target,p,t,rest,v)=>{const d=DEFS[target][p],had=has(obj.kf,p);
  if(!had&&t>0.03)setKey(obj,p,0,clampV(d,rest));
  return setKey(obj,p,t,clampV(d,v))};
 const delKey=(obj,p,i)=>{const tr=obj.kf&&obj.kf[p];if(!tr)return;tr.splice(i,1);if(!tr.length)delete obj.kf[p];if(!Object.keys(obj.kf).length)delete obj.kf};
 const moveKey=(obj,p,i,t)=>{const tr=obj.kf[p],k=tr[i];t=Math.max(0,+(+t).toFixed(3));
  if(tr.some((o,j)=>j!==i&&Math.abs(o.t-t)<0.02))return i;k.t=t;tr.sort((a,b)=>a.t-b.t);return tr.indexOf(k)};
 const rest=(target,p,x)=>{const d=DEFS[target][p];return d?d.rest(x):0};
 return{EASES,ELAB,DEFS,ease,val,evalTracks,has,textTracks,keyAt,setKey,addKey,delKey,moveKey,rest,clampV};
})();
let KFV=null;     /* keyframe values of the lyric line being drawn right now (null = none) */
/* Dragged text position: remembered between visits. */
const POSKEY='lyricsStudioTextPos';
const savePos=()=>{try{localStorage.setItem(POSKEY,JSON.stringify({posX:S.posX,posY:S.posY}))}catch(e){}};
try{const p=JSON.parse(localStorage.getItem(POSKEY)||'null');if(p&&Number.isFinite(p.posX)&&Number.isFinite(p.posY)){S.posX=p.posX;S.posY=p.posY}}catch(e){}
const hasPos=T=>Number.isFinite(T.posX)&&Number.isFinite(T.posY);
const showOff=()=>{const e=$('offv');if(e)e.textContent=(S.offset||0).toFixed(2)};

/* ---------- style panel (tabs) ---------- */
let PG={},curTab=null;
function showTab(name){
 curTab=name;if(name!=='Video FX')styleCurTab=name;const tb=$('ptabs');
 Object.keys(PG).forEach(n=>{PG[n].hidden=n!==name});
 tb.querySelectorAll('button').forEach(b=>b.classList.toggle('on',b.dataset.tab===name));
 const b=tb.querySelector('button.on'),ind=tb.querySelector('.ind');
 if(b&&ind){ind.style.left=b.offsetLeft+'px';ind.style.width=b.offsetWidth+'px'}
}
window.addEventListener('resize',()=>{if(curTab)showTab(curTab)});
function buildPanel(){
 const p=$('panel'),tb=$('ptabs');p.innerHTML='';tb.innerHTML='';$('videoPanel').innerHTML='';PG={};let g=null;
 SPEC.forEach(([k,label,type,opt])=>{
  if(type==='head'){
   if(!PG[opt]){const d=document.createElement('div');d.className='pgroup';d.hidden=true;p.appendChild(d);PG[opt]=d}
   const sec=document.createElement('div');sec.className='psec';PG[opt].appendChild(sec);g=sec;
   const h=document.createElement('div');h.className='head';h.textContent=label;g.appendChild(h);return}
  if(type==='note'){const d=document.createElement('div');d.className='pnote';d.textContent=label;g.appendChild(d);return}
  const l=document.createElement('label');let h='';
  if(type==='check'){l.className='chk';h=`<input data-k="${k}" type="checkbox"> ${label}`}
  else{
   h=`<span>${label}${type==='range'?` <output id="o_${k}"></output>`:''}</span>`;
   if(type==='select')h+=`<select data-k="${k}">`+opt.map(o=>Array.isArray(o)?`<option value="${o[0]}">${o[1]}</option>`:`<option style="font-family:'${o}'">${o}</option>`).join('')+'</select>';
   else if(type==='color')h+=`<input data-k="${k}" type="color">`;
   else h+=`<input data-k="${k}" type="${type}" min="${opt[0]}" max="${opt[1]}" step="${opt[2]}">`;
  }
  l.innerHTML=h;g.appendChild(l);
 });
 Object.keys(PG).filter(n=>n!=='Video FX').forEach(n=>{const b=document.createElement('button');b.textContent=n;b.dataset.tab=n;b.onclick=()=>{showTab(n);if(workspaceCur==='style')refreshFeatureJump()};tb.appendChild(b)});
  if(PG['Video FX'])$('videoPanel').appendChild(PG['Video FX']);
  // Keep the cinematic effect's timeline buttons immediately beside its controls.
  const cineHead=document.querySelector('#videoPanel [data-k="lboxAnim"]')?.closest('.psec');
  if(cineHead){
   const tools=document.createElement('div');tools.className='cinema-actions';
   tools.innerHTML='<button type="button" class="sec tiny" id="cinMarkStart" title="Start the bar effect at this playhead position">Start = playhead</button><button type="button" class="sec tiny" id="cinMarkEnd" title="Finish the effect at this playhead position">End = playhead</button><button type="button" id="cinPreview" title="Seek to the beginning of the moving part and play it">▶ Preview movement</button><div class="cinema-note" id="cinemaNote">Set bar height, then position the effect on the purple Cinematic bars timeline lane.</div>';
   cineHead.appendChild(tools);
   $('cinMarkStart').onclick=()=>{
    if(!vdur()){toast('Import a video first.');return}
    pushTl();const v=clamp(PV.currentTime||0,0,Math.max(0,vdur()-.5));
    S.lboxStart=+v.toFixed(2);if(!(S.lboxEnd>S.lboxStart+.3))S.lboxEnd=+Math.min(vdur(),v+5).toFixed(2);
    refreshCineControls();
   };
   $('cinMarkEnd').onclick=()=>{
    if(!vdur()){toast('Import a video first.');return}
    pushTl();let v=clamp(PV.currentTime||0,0,vdur());
    if(v<=S.lboxStart+.3){toast('Put the playhead after the effect start.');return}
    S.lboxEnd=+v.toFixed(2);refreshCineControls();
   };
   $('cinPreview').onclick=()=>{
    if(!vdur()||!S.lbox){toast('Import a video and raise bar height first.');return}
    const r=cinemaTimes(vdur());const mode=S.lboxAnim||'static';
    const enter=Math.min(r.end-r.start,Math.max(.25,+S.lboxIn||1.5));
    const exit=Math.min(r.end-r.start,Math.max(.25,+S.lboxOut||1.5));
    const from=mode==='out'?Math.max(r.start,r.end-exit-.35):Math.max(0,r.start-.15);
    PV.pause();PV.currentTime=from;PV.play();
   };
  }
 const ind=document.createElement('div');ind.className='ind';tb.appendChild(ind);
 document.querySelectorAll('#panel [data-k], #videoPanel [data-k]').forEach(el=>{
  const h=()=>{const k=el.dataset.k,T=srcOf(k);
   if(el.type==='checkbox')T[k]=el.checked;
   else if(el.type==='range'||el.type==='number')T[k]=parseFloat(el.value)||0;
   else T[k]=el.value;
   if(el.type==='range')$('o_'+k).textContent=T[k];
   if(k==='vpos'||k==='hpos'||k==='margin'){if(T===S){T.posX=null;T.posY=null}else{delete T.posX;delete T.posY}savePos()}
   if(k==='offset')showOff();
   if(k==='lineLayout')syncLayoutPresets();
    if(k==='lboxAnim'&&T===S&&T[k]!=='static'&&vdur()>0&&!(S.lboxEnd>S.lboxStart+.3)){
     // A newly chosen transition is placed HERE, rather than invisibly at the end of a long video.
     const start=clamp(PV.currentTime||0,0,Math.max(0,vdur()-2));
     S.lboxStart=+start.toFixed(2);S.lboxEnd=+Math.min(vdur(),start+Math.max(4,+S.lboxIn+(+S.lboxOut||1.5)+1)).toFixed(2);
     syncPanel();
    }
    if(k==='lboxStart'&&vdur()&&!(S.lboxEnd>S.lboxStart+.3))S.lboxEnd=+Math.min(vdur(),S.lboxStart+5).toFixed(2);
    if(['lbox','lboxAnim','lboxIn','lboxOut','lboxStart','lboxEnd'].includes(k))refreshCineControls();
   if(k==='boxFull'&&T.boxFull){T.box=false;if(T.boxColor==='#000000'){T.boxColor='#ffffff';T.boxOpacity=96}if(T.color==='#ffffff')T.color='#101015';syncPanel()}
   if(k==='box'&&T.box){T.boxFull=false;syncPanel()}
   renderOverlay()};
  el.addEventListener('input',h);el.addEventListener('change',h);
 });
 syncPanel();
 showTab(Object.keys(PG)[0]);
 requestAnimationFrame(()=>showTab(curTab));
}
function syncPanel(){
 document.querySelectorAll('#panel [data-k], #videoPanel [data-k]').forEach(el=>{const k=el.dataset.k,T=srcOf(k),dis=curLook>=0&&!MIX.includes(k);
  if(el.type==='checkbox')el.checked=!!T[k];else el.value=T[k];
  if(el.type==='range')$('o_'+k).textContent=T[k];
  el.disabled=dis;const lb=el.closest('label');if(lb)lb.classList.toggle('dis',dis)});
 showOff();if(typeof syncLayoutPresets==='function'&&$('layoutPresets'))syncLayoutPresets();
}
function refreshLooks(){
 const sel=$('lookSel');
 sel.innerHTML='<option value="-1">Main style (all lines)</option>'+LOOKS.map((L,i)=>`<option value="${i}">Look ${i+1}</option>`).join('');
 sel.value=String(curLook);$('lookDel').disabled=curLook<0;
 $('looknote').textContent=curLook<0
  ?'Make extra looks (a different font, size, colors or position) and give them to single lines, or mix them automatically in the Lyrics tab.'
  :`Editing Look ${curLook+1}. Only font, size, bold/italic, UPPERCASE, colors and position can differ per line, the other controls are greyed out. Pause the video to see the look.`;
 syncPanel();renderCues();
}
$('lookSel').onchange=()=>{curLook=+$('lookSel').value;refreshLooks()};
$('lookNew').onclick=()=>{
 if(LOOKS.length>=6){$('looknote').textContent='That is the maximum of 6 extra looks.';return}
 const L={};MIX.forEach(k=>{if(k!=='posX'&&k!=='posY')L[k]=S[k]});LOOKS.push(L);curLook=LOOKS.length-1;refreshLooks()};
$('lookDel').onclick=()=>{
 if(curLook<0)return;const k=curLook+1;
 cues.forEach(c=>{if(c.v===k)c.v=0;else if(c.v>k)c.v--});
 LOOKS.splice(curLook,1);curLook=-1;refreshLooks()};
/* Which groups of settings a preset replaces. Unticked groups keep what they have now. */
const PGROUPS=[
 ['Text','font size bold italic upper color opacity fill tblur'],
 ['Outline & shadow','outlineOn outline outlineColor outlineOpacity shadow shadowOpacity'],
 ['Glow','glow glowColor glowOpacity gint'],
 ['Glass & neon','lsat lcon lbright ltint ltintAmt lhue lneon lneonColor lneonSize lneonThresh lneonLocal ledge ledgeColor ledgeSize ledgeSens ledgeKeep'],
 ['Box','box boxFull boxColor boxOpacity boxPad boxWidth boxHeight'],
 ['Position & fade','vpos hpos margin posX posY fade'],
 ['Animation','anim animOrder animSpan animFade animOut'],
 ['Video effects','vblur bright contrast sat boost cTemp cTint cHue cGamma cGray cSepia cInvert vig grain sharp rgbs lbox lboxAnim lboxIn lboxOut lboxStart lboxEnd tZoom tRot tFill tFlipH tFlipV post duoOn duoDark duoLight pix edge flick shake shakeSpd'],
 ['Motion blur','mbAngle mbMode hfrFps mbSamples']
].map(([n,k])=>({n,keys:k.split(' '),on:n!=='Motion blur'}));
PGROUPS.forEach(G=>{
 const l=document.createElement('label'),i=document.createElement('input');i.type='checkbox';i.checked=G.on;l.className=G.on?'on':'';
 if(G.n==='Motion blur')l.title='Off by default: applying caption presets should not reset your motion-blur settings';
 l.appendChild(i);l.appendChild(document.createTextNode(G.n));
 i.onchange=()=>{G.on=i.checked;l.classList.toggle('on',i.checked)};
 $('pscope').appendChild(l)});
function applyPreset(n){
 const P=PRESETS[n],ns=Object.assign({},S);
 PGROUPS.forEach(G=>{if(G.on)G.keys.forEach(k=>{ns[k]=P[k]!==undefined?P[k]:DEF[k]})});
 ns.lineLayout=P.lineLayout!==undefined?P.lineLayout:S.lineLayout;
 S=ns;
}
const pList=$('presets'),pTog=$('pToggle');
let presetPage=0;
function pMenu(open){pList.hidden=!open;pTog.setAttribute('aria-expanded',open?'true':'false');if(open)renderPresetPage()}
pTog.onclick=e=>{e.stopPropagation();pMenu(pList.hidden)};
document.addEventListener('click',e=>{if(!pList.hidden&&!e.target.closest('.pmenu'))pMenu(false)});
document.addEventListener('keydown',e=>{if(e.key==='Escape')pMenu(false)});
function renderPresetPage(){
 pList.replaceChildren();const [heading,names]=PRESET_GROUPS[presetPage];
 const nav=document.createElement('div');nav.className='preset-pager';
 const prev=document.createElement('button');prev.className='sec';prev.textContent='‹';prev.title='Previous preset page';
 const title=document.createElement('span');title.textContent=heading+'  ·  '+(presetPage+1)+' / '+PRESET_GROUPS.length;
 const next=document.createElement('button');next.className='sec';next.textContent='›';next.title='Next preset page';
 prev.onclick=e=>{e.stopPropagation();presetPage=(presetPage+PRESET_GROUPS.length-1)%PRESET_GROUPS.length;renderPresetPage()};
 next.onclick=e=>{e.stopPropagation();presetPage=(presetPage+1)%PRESET_GROUPS.length;renderPresetPage()};
 nav.append(prev,title,next);pList.appendChild(nav);
 const grid=document.createElement('div');grid.className='preset-page-items';
 names.forEach(n=>{const b=document.createElement('button');b.className='sec';b.textContent=n;
  b.classList.toggle('cur',$('pCur').textContent===n);
  b.onclick=()=>{if(curLook>=0){curLook=-1;refreshLooks()}applyPreset(n);syncPanel();renderOverlay();
   savePos();$('pCur').textContent=n;pMenu(false)};
  grid.appendChild(b)});
 pList.appendChild(grid);
}
const LAYOUT_PRESETS=[['normal','Original'],['stack3','3 equal rows'],['stack2','2 equal rows'],['single','1 row']];
const layoutBox=$('layoutPresets');
function syncLayoutPresets(){layoutBox.querySelectorAll('button').forEach(b=>{const on=(srcOf('lineLayout').lineLayout||'normal')===b.dataset.layout;
 b.classList.toggle('on',on);b.setAttribute('aria-pressed',String(on))})}
LAYOUT_PRESETS.forEach(([val,label])=>{const b=document.createElement('button');b.type='button';b.className='sec';b.dataset.layout=val;
 b.textContent=label;b.onclick=()=>{srcOf('lineLayout').lineLayout=val;syncPanel();syncLayoutPresets();
 lcKey='';lcLinesKey='';renderOverlay();flush()};layoutBox.appendChild(b)});
syncLayoutPresets();

/* Pill buttons that mirror a hidden <select> (the select keeps holding the value). */
function pillsFor(selId,boxId){
 const sel=$(selId),box=$(boxId);
 const sync=()=>box.querySelectorAll('button').forEach(b=>b.classList.toggle('on',b.dataset.v===sel.value));
 [...sel.options].forEach(o=>{const b=document.createElement('button');b.type='button';b.className='sec';b.textContent=o.textContent;b.dataset.v=o.value;
  b.onclick=()=>{sel.value=o.value;sel.dispatchEvent(new Event('change'));sync()};box.appendChild(b)});
 sel.addEventListener('change',sync);sync();
}
pillsFor('chunk','chunkPills');

/* ---------- preview ---------- */
function fit(){
 const v=PV,st=$('stage');
 const vw=v.videoWidth||1920,vh=v.videoHeight||1080;
 const wrap=$('stagewrap'),full=fsEl()===$('player');
 const mini=$('player').classList.contains('mini')&&!full;
 const maxW=wrap.clientWidth-(full?0:12),maxH=wrap.clientHeight-(full?0:12);
 const cl=document.body.classList,closed=cl.contains('hideL')||cl.contains('hideR');
 const s=Math.min(maxW/vw,maxH/vh)*(full?1:closed?0.98:pScale);
 st.style.width=Math.floor(vw*s)+'px';st.style.height=Math.floor(vh*s)+'px';lcKey='';lcLinesKey='';
}
let fsPlaceholder=null;
function movePlayerToFullscreenLayer(){
 const p=$('player');
 if(fsPlaceholder||!p.parentNode)return;
 fsPlaceholder=document.createComment('player position');
 p.parentNode.insertBefore(fsPlaceholder,p);
 document.body.appendChild(p);
}
function restorePlayerFromFullscreenLayer(){
 if(!fsPlaceholder)return;
 const p=$('player');
 if(fsPlaceholder.parentNode)fsPlaceholder.parentNode.insertBefore(p,fsPlaceholder);
 fsPlaceholder.remove();fsPlaceholder=null;
}
function fsEl(){return document.fullscreenElement||($('player').classList.contains('fakefs')?$('player'):null)}
function fsChanged(){
 const full=!!fsEl();
 if(!full)restorePlayerFromFullscreenLayer();
 $('fs').textContent=full?'Exit fullscreen':'Fullscreen';
 syncFullscreenTransport();
 fit();setTimeout(fit,120);setTimeout(fit,400)
}
function toggleFs(){
 const p=$('player'),a=window.pywebview&&window.pywebview.api;
 if(a){ /* borderless EXE window: make the whole window fullscreen (the browser's own fullscreen only fills the window) */
  const on=!p.classList.contains('fakefs');
  if(on)movePlayerToFullscreenLayer();
  p.classList.toggle('fakefs',on);document.body.classList.toggle('fsmode',on);
  try{const r=a.set_fullscreen(on);if(r&&r.catch)r.catch(()=>{})}catch(e){}
  fsChanged();return}
 if(document.fullscreenElement){document.exitFullscreen()}
 else if(p.requestFullscreen){p.requestFullscreen().catch(()=>{})}
 else if(p.webkitRequestFullscreen){p.webkitRequestFullscreen()}
}
document.addEventListener('keydown',e=>{
 if(!(window.pywebview&&window.pywebview.api))return;
 if(e.key==='Escape'&&$('player').classList.contains('fakefs')){e.preventDefault();toggleFs()}
 else if(e.key==='F11'){e.preventDefault();toggleFs()}
});
$('fs').onclick=toggleFs;

$('stage').ondblclick=toggleFs;
$('stage').onclick=()=>{if(fsEl()&&vidLoaded){const v=PV;v.paused?v.play():v.pause()}};
document.addEventListener('fullscreenchange',fsChanged);
function setActive(i){
 if(i===activeIdx)return;
 const o=$('cue'+activeIdx);if(o)o.classList.remove('on');
 activeIdx=i;const n=$('cue'+i);if(n)n.classList.add('on');
}
const rgba=(hex,a)=>{const n=parseInt(hex.slice(1),16);return `rgba(${n>>16&255},${n>>8&255},${n&255},${a})`};
const mixHex=(a,b,t)=>{const p=h=>[1,3,5].map(i=>parseInt(h.slice(i,i+2),16)),x=p(a),y=p(b);
 return '#'+x.map((v,i)=>Math.round(v+(y[i]-v)*t).toString(16).padStart(2,'0')).join('')};
let cueTimeline=null;
function cueIndex(){
 if(cueTimeline?.source===cues&&cueTimeline.starts.length===cues.length)return cueTimeline;
 const starts=cues.map(c=>c.start);
 let ordered=true,disjoint=true;
 for(let i=1;i<cues.length;i++){
  if(starts[i]<starts[i-1])ordered=false;
  if(starts[i]<cues[i-1].end)disjoint=false;
 }
 cueTimeline={source:cues,starts:ordered?starts:starts.sort((a,b)=>a-b),ordered,disjoint:ordered&&disjoint};
 return cueTimeline;
}
function cueBound(starts,t,offset,after){
 let lo=0,hi=starts.length;
 while(lo<hi){
  const mid=Math.floor((lo+hi)/2),value=starts[mid]+offset;
  if(after?value<=t:value<t)lo=mid+1;
  else hi=mid;
 }
 return lo;
}
function activeCueIndex(t,off){
 const index=cueIndex();
 if(!index.disjoint)return cues.findIndex(c=>c.start+off<=t&&t<c.end+off);
 const i=cueBound(index.starts,t,off,true)-1;
 return i>=0&&t<cues[i].end+off?i:-1;
}
function nextCueIndex(t,off){
 const index=cueIndex();
 const i=index.ordered?cueBound(index.starts,t,off,false):cues.findIndex(c=>c.start+off>=t);
 return i>=0&&i<cues.length?i:cues.length-1;
}
function chained(i){
 const c=cues[i];if(!c)return false;
 const starts=cueIndex().starts;
 const j=Math.max(cueBound(starts,c.end-.02,0,false),cueBound(starts,c.start,0,true));
 return j<starts.length&&starts[j]<=c.end+.12;
}
/* The line on screen uses its own look: the overlay code below reads the global style S, so S is
   swapped for this line's style while it draws. */
let SHOWN=null;
/* libass scales the font cell to the requested ASS height. CSS sizes the em instead. */
const _cell={};let _cx=null;
function fontFit(H){
 const key=S.font+'|'+S.bold+'|'+S.italic;let r=_cell[key];
 if(r===undefined){
  r=1.15;try{_cx=_cx||document.createElement('canvas').getContext('2d');
   _cx.font=`${S.italic?'italic ':''}${S.bold?700:400} 100px '${S.font}',sans-serif`;
   const m=_cx.measureText('Hg');if(m.fontBoundingBoxAscent!==undefined&&m.fontBoundingBoxAscent+m.fontBoundingBoxDescent>0)r=(m.fontBoundingBoxAscent+m.fontBoundingBoxDescent)/100}catch(e){}
  _cell[key]=r}
 const vh=PV.videoHeight||1080,fontPx=Math.max(6,Math.round(vh*S.size/100))*H/vh;
 return {px:fontPx/r,lh:fontPx};
}
let ANCH={hpos:'center',vpos:'bottom'};
const _fl=new Set();
function ensureFont(n){if(!n||_fl.has(n)||!GFONTS.includes(n))return;_fl.add(n);
 try{document.fonts.load('40px "'+n+'"').then(()=>{for(const k in _cell)delete _cell[k];lcKey='';lcLinesKey='';renderOverlay()})}catch(e){}}
function renderOverlay(){
 const v=PV,t=v.currentTime||0,off=S.offset||0;
 const idx=activeCueIndex(t,off),activeCue=idx>=0;
 const c=activeCue?cues[idx]:(!vidLoaded||v.paused?cues[nextCueIndex(t,off)]:null);
 SHOWN=c;
 let E=effStyle(c);
 // When paused between captions, show the look being edited as a sample. On top of an actual
 // caption, always show that caption's saved look so preview matches the export selection.
 if(!activeCue&&curLook>=0&&LOOKS[curLook]&&(v.paused||!vidLoaded))E=Object.assign({},S,pickMix(LOOKS[curLook]));
 ANCH={hpos:E.hpos,vpos:E.vpos};ensureFont(E.font);
 KFV=null;
 {const tr=c?KF.textTracks(c):null;
  if(tr){const kv=KF.evalTracks(tr,activeCue?Math.max(0,t-c.start-off):0,'text');
   E=Object.assign({},E);
   ['color','glowColor','outline'].forEach(k=>{if(kv[k]!==undefined)E[k]=kv[k]});
   if(kv.blur!==undefined)E.tblur=kv.blur;
   if(kv.glow!==undefined)E.glow=kv.glow;
   KFV={dx:kv.x||0,dy:kv.y||0,sc:kv.scale===undefined?1:kv.scale/100,rot:kv.rot||0,op:kv.opacity===undefined?1:kv.opacity/100,sp:kv.spacing||0};
   KFV.sig=[KFV.dx,KFV.dy,KFV.sc,KFV.rot,KFV.sp].join(',')}}
 const gk=(S.gint===undefined?100:S.gint)/100;
 E=Object.assign({},E,{glow:E.glow*gk,lneon:E.lneon*gk,ledge:E.ledge*gk});
 const saved=S;S=E;try{renderOverlayCore(t,off,idx,c)}finally{S=saved}
 if(typeof animSync==='function')animSync();
}
let _cg='',_fxk='',_shk=0;
let _cineRAF=0,_cineHeight=-1;
function cineEase(x){x=Math.min(1,Math.max(0,x));return x*x*(3-2*x)}
function cineFraction(t,duration){
 const mode=S.lboxAnim||'static';
 if(!['in','out','inout'].includes(mode)){const r=cinemaTimes(Math.max(.1,duration||0));return t>=r.start&&t<r.end?1:0;}
 const d=Math.max(.1,duration||0),r=cinemaTimes(d),len=r.end-r.start;
 const ins=Math.min(len*.48,Math.max(.25,Number(S.lboxIn)||1.5));
 const outs=Math.min(len*.48,Math.max(.25,Number(S.lboxOut)||1.5));
 if(t<r.start||t>=r.end)return 0;
 let amount=1;
 if(mode==='in'||mode==='inout')amount*=cineEase((t-r.start)/ins);
 if(mode==='out'||mode==='inout')amount*=1-cineEase((t-(r.end-outs))/outs);
 return Math.min(1,Math.max(0,amount));
}
function updateCinematicBars(){
 _cineRAF=0;
 const lb=Math.max(0,Math.min(30,Number(S.lbox)||0));
 const mode=S.lboxAnim||'static',t=PV.currentTime||0,d=PV.duration||0;
 const amount=cineFraction(t,d);
 const height=Number((lb*amount).toFixed(4));
 if(height!==_cineHeight){_cineHeight=height;
  for(const id of ['fxbar1','fxbar2']){const s=$(id).style;s.display=height>0?'block':'none';s.height=height+'%'}}
 const animating=!!lb&&!PV.paused&&(mode==='in'||mode==='out'||mode==='inout')&&(
  ((mode==='in'||mode==='inout')&&t>=cinemaTimes(Math.max(.1,d)).start-.15&&t<cinemaTimes(Math.max(.1,d)).start+(Number(S.lboxIn)||1.5)+.15)||
  ((mode==='out'||mode==='inout')&&d>0&&t>=cinemaTimes(d).end-(Number(S.lboxOut)||1.5)-.15&&t<cinemaTimes(d).end+.1));
 if(animating&&!document.hidden)_cineRAF=requestAnimationFrame(updateCinematicBars);
}
function kickCinematicBars(){
 if(_cineRAF){cancelAnimationFrame(_cineRAF);_cineRAF=0}
 updateCinematicBars();
}

function setCss(el,s){if(el._cs===s&&el.getAttribute('style')===el._ca)return;el.style.cssText=s;el._cs=s;el._ca=el.getAttribute('style')}
function colorFx(){
 let f='';const T=(S.cTemp||0)/100,N=(S.cTint||0)/100,g=Math.max(.4,Math.min(2.5,(S.cGamma||100)/100));
 if(Math.abs(T)>1e-6||Math.abs(N)>1e-6||Math.abs(g-1)>0.004){
  const k=T+'|'+N+'|'+g;
  if(k!==_cg){_cg=k;const rg=1+0.25*T+0.15*N,gg=1-0.2*N,bg=1-0.25*T+0.15*N;
   $('cgM').setAttribute('values',rg+' 0 0 0 0 0 '+gg+' 0 0 0 0 0 '+bg+' 0 0 0 0 0 1 0');
   ['cgR','cgG','cgB'].forEach(i=>$(i).setAttribute('exponent',String(1/g)))}
  f+='url(#cgrade) '}
 if(Math.abs(S.cHue||0)>0.5)f+='hue-rotate('+S.cHue+'deg) ';
 if((S.cGray||0)>0)f+='grayscale('+S.cGray/100+') ';
 if((S.cSepia||0)>0)f+='sepia('+S.cSepia/100+') ';
if((S.cInvert||0)>0)f+='invert('+S.cInvert/100+') ';
 if((S.post||0)>=2){const n=Math.round(S.post);if(n!==_pn){_pn=n;const tv=[];for(let i=0;i<n;i++)tv.push((i/(n-1)).toFixed(4));['cpR','cpG','cpB'].forEach(i=>$(i).setAttribute('tableValues',tv.join(' ')))}f+='url(#cpost) '}
 if(S.duoOn){const k=S.duoDark+S.duoLight;if(k!==_dk){_dk=k;const d=hx3(S.duoDark),l=hx3(S.duoLight);['cdR','cdG','cdB'].forEach((id,j)=>{$(id).setAttribute('slope',(l[j]-d[j]).toFixed(4));$(id).setAttribute('intercept',d[j].toFixed(4))})}f+='url(#cduo) '}
 if((S.flick||0)>0){const tt=PV.currentTime||0;f+='brightness('+(1+(S.flick/100)*0.45*Math.sin(tt*37)*Math.sin(tt*91+1.3)).toFixed(3)+') '}
 return f}
let _pn=-1,_dk='';
function hx3(h){h=String(h||'#000000').replace('#','');if(h.length===3)h=h.split('').map(c=>c+c).join('');return[0,2,4].map(i=>(parseInt(h.substr(i,2),16)||0)/255)}
function fxExtras(W,H){
 const vig=S.vig||0,gr=S.grain||0,lb=S.lbox||0,vw=PV.videoWidth||1920,vh=PV.videoHeight||1080;
 let z=(S.tZoom||100)/100;const rot=S.tRot||0;
 if(S.tFill&&Math.abs(rot)>0.01){const th=Math.abs(rot)*Math.PI/180;z*=Math.cos(th)+Math.sin(th)*Math.max(vw/vh,vh/vw)}
 const tf=(Math.abs(z-1)<1e-6&&!rot&&!S.tFlipH&&!S.tFlipV)?'scale(1)':'scale('+z+') rotate('+rot+'deg) scale('+(S.tFlipH?-1:1)+','+(S.tFlipV?-1:1)+')';
 {const a=(S.shake||0)/100;if(a>0){const tt=PV.currentTime||0,sp=(S.shakeSpd||50)/50,k=1+2*a;$('stage').style.setProperty('--vsh','scale('+k.toFixed(4)+') translate('+(a*100*Math.sin(tt*47*sp)).toFixed(3)+'%,'+(a*100*Math.sin(tt*61*sp+2)).toFixed(3)+'%)');_shk=1}else if(_shk){_shk=0;$('stage').style.setProperty('--vsh','scale(1)')}}
 kickCinematicBars();
 const key=[vig,gr,tf].join('|');if(key===_fxk)return;_fxk=key;
 $('stage').style.setProperty('--vt',tf);
 const a=$('fxvig').style;a.display=vig>0?'block':'none';a.background='radial-gradient(ellipse at center,rgba(0,0,0,0) '+(60-vig*0.35)+'%,rgba(0,0,0,'+(vig/100*0.9)+') 100%)';
 const g=$('fxgrain').style;g.display=gr>0?'block':'none';g.opacity=String(gr/100*0.6);
}
const STG={w:0,h:0};
try{new ResizeObserver(es=>{const t=es[es.length-1].target;STG.w=t.clientWidth;STG.h=t.clientHeight}).observe($('stage'))}catch(e){}
function lyricLayoutText(text,mode){
 if(!mode||mode==='normal')return text;
 const words=String(text).replace(/\\N/g,' ').trim().split(/\s+/).filter(Boolean);
 if(!words.length)return text;
 if(mode==='single')return words.join(' ');
 const n=mode==='stack3'?3:mode==='stack2'?2:0;
 if(!n)return text;
 const rows=Math.min(n,words.length),out=[];
 for(let i=0;i<rows;i++)out.push(words.slice(Math.floor(i*words.length/rows),Math.floor((i+1)*words.length/rows)).join(' '));
 return out.join('\n');
}
function renderOverlayCore(t,off,idx,cue){
 const st=$('stage'),ov=$('ov'),ln=$('line'),v=PV;
 const H=STG.h||st.clientHeight,W=STG.w||st.clientWidth;if(!H)return;
 const sc=H/1080;
 renderImages(t);
 /* video effects (approximate CSS version of the ffmpeg filters) */
 const fx=colorFx()+`blur(${(S.vblur*sc).toFixed(2)}px) saturate(${(S.sat/100*(1+S.boost/100*0.6)).toFixed(2)}) contrast(${S.contrast/100}) brightness(${1+S.bright/100})`+adjCss(t,sc);
 if(fx!==lastFx){$('stage').style.setProperty('--vf',fx);lastFx=fx}
 fxExtras(W,H);
 /* which line */
 let text='',alpha=1,pp=1;
 if(idx>=0){text=cues[idx].text;
  if(S.fade>0&&!v.paused){const f=Math.min(S.fade/1000,(cues[idx].end-cues[idx].start)/3);alpha=Math.max(0,Math.min(1,(t-cues[idx].start-off)/f,((S.animOut&&S.anim!=='none')||chained(idx)?1:(cues[idx].end+off-t)/f)))}
  pp=1}
 else if(!vidLoaded||v.paused){
  if(cue)text=cue.text;
  else text='Your lyrics will look like this'}
 setActive(idx);
 if(KFV)alpha*=KFV.op;
 if(!text){ov.style.display='none';$('lybg').style.display='none';letterLayer(false,'',1,fx,W,H);return}
 const ff=fontFit(H),fs=ff.px,ow=(S.outlineOn===false?0:S.outline)*sc,sh=S.shadow*sc,pad=H*Math.max(.5,Math.min(8,Number(S.boxPad)||1.2))/100,mv=H*S.margin/100;
 const jc={bottom:'flex-end',middle:'center',top:'flex-start'}[S.vpos];
 const al={left:'flex-start',center:'center',right:'flex-end'}[S.hpos];
 const dragged=hasPos(S),axp={left:0,center:50,right:100}[S.hpos],ayp={top:0,middle:50,bottom:100}[S.vpos];
 setCss(ov,dragged?`position:absolute;inset:0;display:block;opacity:${alpha};pointer-events:none`
  :`position:absolute;inset:0;display:flex;flex-direction:column;justify-content:${jc};align-items:${al};padding:${S.vpos==='top'?mv:0}px ${W*0.05}px ${S.vpos==='bottom'?mv:0}px;opacity:${alpha};pointer-events:none`);
 /* White/colored lyric panel: a separate layer so the text stays crisp and clickable.
    A full-frame panel still uses the same controls as export. */
 if(S.boxFull&&vidLoaded){
  const bgw=Math.max(20,Math.min(100,Number(S.boxWidth)||100));
  const bgh=Math.max(10,Math.min(100,Number(S.boxHeight)||100));
  setCss($('lybg'),`position:absolute;left:50%;top:50%;width:${bgw}%;height:${bgh}%;transform:translate(-50%,-50%);background:${rgba(S.boxColor,S.boxOpacity/100)};display:block;pointer-events:none;opacity:${alpha};`);
 }else setCss($('lybg'),'display:none;');
 /* The line is drawn as three stacked copies so each part has its own opacity:
    glow/shadow underneath, outline in the middle, the letter fill on top. */
 const lg=$('lg'),lo=$('lo'),lf=$('lf'),laidOut=lyricLayoutText(text,S.lineLayout),shown=S.upper?laidOut.toUpperCase():laidOut;
 let css=`font-family:'${S.font}',sans-serif;font-size:${fs}px;line-height:${ff.lh}px;font-weight:${S.bold?700:400};font-style:${S.italic?'italic':'normal'};text-align:${S.hpos};white-space:pre-wrap;max-width:100%;display:grid;`;
 if(dragged)css+=`position:absolute;left:${S.posX}%;top:${S.posY}%;width:max-content;max-width:${W*0.9}px;`;
 if(S.box&&!S.boxFull)css+=`background:${rgba(S.boxColor,S.boxOpacity/100)};padding:${pad}px;`;
 if(S.tblur>0)css+=`filter:blur(${(S.tblur*sc).toFixed(2)}px);`;
 const lay='grid-area:1/1;';
 const see=!(S.box&&!S.boxFull)&&(S.opacity/100*S.fill/100<0.995);
 {const sc2=(pp<0.999&&!see)?` scale(${pp.toFixed(3)})`:'';
  /* keyframed move / turn / scale: turning and scaling happen around the text's anchor point, like the export */
  const kt=KFV?`translate(${(KFV.dx*W/100).toFixed(2)}px,${(KFV.dy*H/100).toFixed(2)}px) `:'',
   kr=KFV&&(KFV.rot||Math.abs(KFV.sc-1)>1e-6)?` rotate(${KFV.rot}deg) scale(${KFV.sc})`:'';
  if(dragged)css+=`transform:${kt}translate(-${axp}%,-${ayp}%)${kr}${sc2};transform-origin:${axp}% ${ayp}%;`;
  else if(sc2||kt||kr)css+=`transform:${kt}${kr}${sc2};transform-origin:${S.hpos} ${S.vpos==='top'?'top':S.vpos==='middle'?'center':'bottom'};`}
 if(KFV&&KFV.sp)css+=`letter-spacing:${(KFV.sp*sc).toFixed(2)}px;`;
 setCss(ln,css);
 setCss(lf,lay+`color:${(S.box&&!S.boxFull)?rgba(S.color,S.opacity/100):rgba(S.color,S.opacity/100*S.fill/100)};`);
 if(S.box&&!S.boxFull){setCss(lg,'display:none');setCss(lo,'display:none')}
 else{
  /* See-through letters: the glow is cut out of the inside of the letters (like the export),
     and the black drop shadow is skipped (the export skips it too). */
  const sd=[],ga=S.glowOpacity/100;
  if(S.glow>0&&!see){
   /* same three layers as the export: wide halo, mid glow, small bright core */
   const g=S.glow*sc,gc=S.glowColor,hot=mixHex(gc,'#ffffff',0.45);
   sd.push(`0 0 ${g*3.2}px ${rgba(gc,ga*0.50)}`,`0 0 ${g*1.5}px ${rgba(gc,ga*0.80)}`);
   /* Match export: the brighter core is present only when an outline is enabled. */
   if(ow>0)sd.push(`0 0 ${g*0.55}px ${rgba(hot,Math.min(1,ga*1.15))}`)}
  if(sh>0&&S.fill>=100)sd.push(`${sh}px ${sh}px 0 ${rgba('#000000',S.shadowOpacity/100)}`);
  if(see&&S.glow>0){
   const g=S.glow*sc,key=g.toFixed(2)+S.glowColor+S.glowOpacity+(ow>0?'r':'s');
   if(key!==lastGC){lastGC=key;
    const hot=mixHex(S.glowColor,'#ffffff',.45);
    const halos=[[1.7,3.2,ga*.5,S.glowColor],[.9,1.5,ga*.8,S.glowColor],
                 [.35,.55,ow>0?Math.min(1,ga*1.15):0,hot]];
    halos.forEach(([spread,blur,opacity,color],i)=>{
     $('haloSpread'+i).setAttribute('radius',(g*spread).toFixed(2));
     $('haloBlur'+i).setAttribute('stdDeviation',(g*blur*.5).toFixed(2));
     $('haloColor'+i).setAttribute('flood-color',color);
     $('haloColor'+i).setAttribute('flood-opacity',opacity.toFixed(3));
    })}
   setCss(lg,lay+'color:#000;filter:url(#glowcut);');
  }else setCss(lg,lay+(sd.length?`color:transparent;text-shadow:${sd.join(',')};`:'display:none;'));
  setCss(lo,lay+(ow>0?`color:transparent;-webkit-text-stroke:${S.fill<100?ow:ow*2}px ${rgba(S.outlineColor,S.outlineOpacity/100)};`:'display:none;'));
 }
 setText(shown,idx,t,off);
 letterLayer(see,shown,alpha,fx,W,H);
}
/* The video seen THROUGH see-through letters can have its own tint / saturation / contrast.
   Drawn on a canvas: the letter shapes (measured from the real text layout) cut out a copy of
   the video with the letter-only grade applied. The export does the same with a letter mask. */
let lcKey='',lcLines=[],lcLinesKey='';
let spanKey='',spanSets=[[],[],[]],animA=[],unitsCache=[];
/* Per-letter / per-word fade animation for the preview (same timing as the export). */
function unitsOf(shown,mode){
 const out=[];
 if(mode==='word'){const re=/(\s+)|(\S+)/g;let m;while((m=re.exec(shown)))out.push({a:m.index,b:m.index+m[0].length,u:!!m[2]})}
 else {let offset=0;for(const cp of shown){const end=offset+cp.length;out.push({a:offset,b:end,u:!/\s/u.test(cp)});offset=end}}
 return out;
}
/* Same seeded shuffle as the export (reveal_slots in Python). */
function orderOf(us,shown){
 const toks=us.filter(u=>u.u).map(u=>shown.slice(u.a,u.b)),n=toks.length,o=[];
 for(let i=0;i<n;i++)o.push(i);
 if(S.animOrder!=='random'||n<2)return o;
 let s=0;toks.forEach((tk,k)=>{for(const ch of tk)s=(s+ch.charCodeAt(0)*(k+1))>>>0});
 s=(s+n*7919)>>>0;
 for(let i=n-1;i>0;i--){s=(Math.imul(s,1664525)+1013904223)>>>0;const j=s%(i+1),x=o[i];o[i]=o[j];o[j]=x}
 return o;
}
function setText(shown,idx,t,off){
 const mode=S.anim,use=mode==='letter'||mode==='word',key=shown+'|'+mode,layers=[$('lg'),$('lo'),$('lf')];
 if(key!==spanKey){spanKey=key;
  if(!use){layers.forEach(l=>{l.textContent=shown});spanSets=[[],[],[]];unitsCache=[]}
  else{
   const us=unitsOf(shown,mode);
   spanSets=layers.map(l=>{l.textContent='';return us.map(u=>{const s=document.createElement('span');s.textContent=shown.slice(u.a,u.b);l.appendChild(s);return s})});
   unitsCache=us}
 }
 animA=[];
 if(!use)return;
 const us=unitsCache,n=us.filter(u=>u.u).length;
 let al=us.map(()=>1);
 if(idx>=0&&n>0){
  const c=cues[idx],dur=(c.end-c.start)*1000,tr=(t-c.start-off)*1000;
  const fade=Math.max(1,Math.min(S.animFade,dur*0.5)),span=dur*Math.max(5,Math.min(100,S.animSpan))/100;
  const avail=Math.max(0,dur-fade),w=Math.min(span,avail*(S.animOut?0.5:1)),step=n>1?w/(n-1):0;
  let k=0;const slot=orderOf(us,shown);
  al=us.map(u=>{if(!u.u)return 1;
   let a=Math.max(0,Math.min(1,(tr-slot[k]*step)/fade));
   if(S.animOut){const b0=dur-fade-w+slot[k]*step;a*=Math.max(0,Math.min(1,1-(tr-b0)/fade))}
   k++;return a});
 }
 spanSets.forEach(set=>set.forEach((s,i)=>{s.style.opacity=al[i]}));
 us.forEach((u,i)=>{for(let q=u.a;q<u.b;q++)animA[q]=al[i]});
}
function flatMeasure(fn){
 const st=$('stage'),t=st.style.transform;
 if(!t||t==='none')return fn();
 const tr=st.style.transition;st.style.transition='none';st.style.transform='none';
 try{return fn()}finally{st.style.transform=t;void st.offsetWidth;st.style.transition=tr}
}
function letterLines(shown,W,H){
 const lk=[shown,W,H,S.font,S.bold,S.italic,S.size,S.hpos,S.vpos,S.margin,S.posX,S.posY,S.anim,KFV?KFV.sig:''].join('|');
 if(lk===lcLinesKey)return lcLines;
 lcLinesKey=lk;const lines=[];let cur=null;
 return flatMeasure(()=>{
 const stR=$('stage').getBoundingClientRect(),r=document.createRange(),tw=document.createTreeWalker($('lf'),NodeFilter.SHOW_TEXT);
 let tn,gi=0;
 while((tn=tw.nextNode())){
  const str=tn.textContent;
  for(let i=0;i<str.length;i++,gi++){
   if(str[i]==='\n')continue;
   r.setStart(tn,i);r.setEnd(tn,i+1);const rc=r.getClientRects();if(!rc.length)continue;const b=rc[0];
   const ch={c:str[i],x:b.left-stR.left,gi};
   if(!cur||Math.abs(b.top-cur.top)>b.height*0.5){cur={top:b.top,y:b.top-stR.top,chars:[ch]};lines.push(cur)}
   else cur.chars.push(ch);
  }
 }
 lcLines=lines.map(l=>({y:l.y,chars:l.chars,x:l.chars[0].x,text:l.chars.map(k=>k.c).join('').replace(/\s+$/,'')}));
 return lcLines;
 });
}
// Build one graded picture before applying the glyph mask, in the same order as _letter_graph.
const glassBuffers={};
function glassContext(name,w,h,read=false){
 let ctx=glassBuffers[name];
 if(!ctx)ctx=glassBuffers[name]=document.createElement('canvas').getContext('2d',{willReadFrequently:read});
 if(ctx.canvas.width!==w||ctx.canvas.height!==h){ctx.canvas.width=w;ctx.canvas.height=h}
 ctx.globalAlpha=1;ctx.globalCompositeOperation='source-over';ctx.filter='none';
 ctx.clearRect(0,0,w,h);return ctx;
}
function glassBloom(plate,w,h,kr,kb){
 const strength=S.lneon/100,threshold=16+219*S.lneonThresh/100,loc=S.lneonLocal/100;
 const pixels=plate.getImageData(0,0,w,h),p=pixels.data;
 const color=hx3(S.lneonColor);
 let local=null;
 if(loc>0){
  const lw=Math.max(2,Math.round(w/8)),lh=Math.max(2,Math.round(h/8));
  const small=glassContext('surround',lw,lh);
  small.drawImage(plate.canvas,0,0,lw,lh);
  const avg=glassContext('average',lw,lh,true);
  avg.filter='blur('+Math.max(1,.05*lh)+'px)';avg.drawImage(small.canvas,0,0);
  const full=glassContext('local',w,h,true);
  full.drawImage(avg.canvas,0,0,w,h);local=full.getImageData(0,0,w,h).data;
 }
 const kg=1-kr-kb;
 for(let i=0;i<p.length;i+=4){
  const y=16+(kr*p[i]+kg*p[i+1]+kb*p[i+2])*219/255;
  const surround=local?16+(kr*local[i]+kg*local[i+1]+kb*local[i+2])*219/255:0;
  const cutoff=Math.max(threshold,(1-loc)*threshold+loc*(surround+14));
  const light=clamp(((y-cutoff)*(1+strength*2.5)-16)*255/219,0,255);
  p[i]=light*color[0];p[i+1]=light*color[1];p[i+2]=light*color[2];
 }
 const bloom=glassContext('bloom',w,h);
 bloom.putImageData(pixels,0,0);
 plate.globalCompositeOperation='screen';plate.globalAlpha=strength;
 plate.filter='blur('+Math.max(.25,S.lneonSize*h/1080)+'px)';
 plate.drawImage(bloom.canvas,0,0);plate.filter='none';
 plate.globalAlpha=1;plate.globalCompositeOperation='source-over';
}
function glassEdges(plate,w,h,kr,kb,sourceHeight){
 // Export finds edges at half output resolution, then upsamples before coloring the two layers.
 const ratio=Math.min(1,sourceHeight/(2*h));
 const ew=Math.max(2,Math.round(w*ratio)),eh=Math.max(2,Math.round(h*ratio));
 const edge=glassContext('edge',ew,eh,true);
 edge.filter='blur('+Math.max(.35,eh/540)+'px)';edge.drawImage(plate.canvas,0,0,ew,eh);edge.filter='none';
 const im=edge.getImageData(0,0,ew,eh),p=im.data,lum=new Float32Array(ew*eh);
 for(let i=0,j=0;i<p.length;i+=4,j++)lum[j]=kr*p[i]+(1-kr-kb)*p[i+1]+kb*p[i+2];
 p.fill(0);
 const threshold=26+(1-clamp(S.ledgeSens,5,100)/100)*70;
 for(let y=1;y<eh-1;y++)for(let x=1;x<ew-1;x++){
  const i=y*ew+x;
  const gx=lum[i-ew+1]+2*lum[i+1]+lum[i+ew+1]-lum[i-ew-1]-2*lum[i-1]-lum[i+ew-1];
  const gy=lum[i+ew-1]+2*lum[i+ew]+lum[i+ew+1]-lum[i-ew-1]-2*lum[i-ew]-lum[i-ew+1];
  p[i*4+3]=clamp((Math.hypot(gx,gy)-threshold)*255/45,0,255);
 }
 edge.putImageData(im,0,0);
 plate.fillStyle=rgba('#000000',1-S.ledgeKeep/100);plate.fillRect(0,0,w,h);
 const strength=S.ledge/100;
 const mask=glassContext('edgeMask',w,h);
 mask.filter='blur('+Math.max(.3,.9*h/1080)+'px)';mask.drawImage(edge.canvas,0,0,w,h);
 for(const [color,sigma,gain,opacity] of [
  [S.ledgeColor,S.ledgeSize*h/1080,1+strength*1.4,strength],
  [mixHex(S.ledgeColor,'#ffffff',.55),0,1.25,strength*.9]]){
  const ink=glassContext('edgeInk',w,h);
  ink.fillStyle=color;ink.fillRect(0,0,w,h);ink.globalCompositeOperation='destination-in';
  ink.drawImage(mask.canvas,0,0);
  plate.globalCompositeOperation='screen';plate.globalAlpha=opacity;
  plate.filter='brightness('+gain+') blur('+sigma+'px)';plate.drawImage(ink.canvas,0,0);
 }
 plate.globalCompositeOperation='source-over';plate.globalAlpha=1;plate.filter='none';
}
function glassPicture(src,fx,w,h){
 const plate=glassContext('plate',w,h,true);
 const fit=Math.min(w/src.videoWidth,h/src.videoHeight);
 const dw=fit*src.videoWidth,dh=fit*src.videoHeight;
 plate.fillStyle='#000';plate.fillRect(0,0,w,h);plate.filter=fx;
 plate.drawImage(src,(w-dw)/2,(h-dh)/2,dw,dh);plate.filter='none';
 const hd=src.videoHeight>=720,kr=hd ? .2126 : .299,kb=hd ? .0722 : .114,kg=1-kr-kb;
 if(S.lsat!=100||S.lcon!=100||S.lbright!=0||S.lhue!=0||S.ltintAmt!=0){
  const im=plate.getImageData(0,0,w,h),p=im.data;
  const tint=hx3(S.ltint).map(v=>v*255),amt=S.ltintAmt/100,sat=S.lsat/100;
  const theta=S.lhue*Math.PI/180,co=Math.cos(theta),si=Math.sin(theta);
  for(let i=0;i<p.length;i+=4){
   const y=kr*p[i]+kg*p[i+1]+kb*p[i+2];
   const u=(p[i+2]-y)/(2*(1-kb)),v=(p[i]-y)/(2*(1-kr));
   const blue=2*(1-kb)*sat*(u*co-v*si),red=2*(1-kr)*sat*(u*si+v*co);
   const luma=(y-130.4)*S.lcon/100+130.4+S.lbright*2.98;
   p[i]=clamp(luma+red,0,255)*(1-amt)+tint[0]*amt;
   p[i+1]=clamp(luma-(kr*red+kb*blue)/kg,0,255)*(1-amt)+tint[1]*amt;
   p[i+2]=clamp(luma+blue,0,255)*(1-amt)+tint[2]*amt;
  }
  plate.putImageData(im,0,0);
 }
 if(S.lneon>0)glassBloom(plate,w,h,kr,kb);
 if(S.ledge>0)glassEdges(plate,w,h,kr,kb,src.videoHeight);
 return plate.canvas;
}
let lastGlassFrame=0;
function letterLayer(see,shown,alpha,fx,W,H){
 const c=$('lcv'),v=PV;
 const on=see&&vidLoaded&&v.el?.readyState>=2&&v.videoWidth&&(Math.abs(S.lsat-100)>0.5||Math.abs(S.lcon-100)>0.5||Math.abs(S.lbright)>0.5||S.ltintAmt>0.5||Math.abs(S.lhue)>0.5||S.lneon>0.5||S.ledge>0.5);
 if(!on){if(c.style.display!=='none')c.style.display='none';lcKey='';lastGlassFrame=0;return}
 // The video still decodes at its original FPS. Only costly glass/neon processing
 // is rate-limited when playing; pausing and scrubbing always redraw immediately.
 const expensive=S.lneon>0.5||S.ledge>0.5;
 const now=performance.now();
 if(expensive&&!v.paused&&c.style.display==='block'&&lastGlassFrame&&now-lastGlassFrame<(liteActive('neon')?115:65)){c.style.opacity=alpha;return}
 lastGlassFrame=now;
 const dpr=Math.max(.5,Math.min(1.5,window.devicePixelRatio||1,Math.sqrt(1280*720/Math.max(1,W*H))));
 const cw=Math.round(W*dpr),ch=Math.round(H*dpr);
 if(c.width!==cw||c.height!==ch){c.width=cw;c.height=ch;lcKey=''}
 c.style.display='block';c.style.opacity=alpha;
 const mbOn=$('mb').style.display==='block',useA=S.anim==='letter'||S.anim==='word';
 const akey=useA?animA.map(a=>Math.round(a*20)).join(','):'';
 const key=[shown,W,H,S.font,S.bold,S.italic,S.size,S.hpos,S.vpos,S.margin,S.posX,S.posY,S.lsat,S.lcon,S.lbright,S.ltint,S.ltintAmt,S.lhue,S.lneon,S.lneonColor,S.lneonSize,S.lneonThresh,S.lneonLocal,S.ledge,S.ledgeColor,S.ledgeSize,S.ledgeSens,S.ledgeKeep,fx,v.clipId,v.currentTime,v.el.currentTime,v.paused,v.el.currentSrc,mbOn,dpr,akey,KFV?.sig].join('|');
 if(key===lcKey)return;lcKey=key;
 const ctx=c.getContext('2d'),fs=fontFit(H).px,src=v.el; // native full-rate source; blur trails are transparent
 ctx.setTransform(dpr,0,0,dpr,0,0);
 ctx.globalAlpha=1;ctx.globalCompositeOperation='source-over';ctx.clearRect(0,0,W,H);
 ctx.fillStyle='#000';ctx.textAlign='left';ctx.textBaseline='alphabetic';
 ctx.font=`${S.italic?'italic ':''}${S.bold?700:400} ${fs}px '${S.font}',sans-serif`;
 letterLines(shown,W,H).forEach(l=>{
  const m=ctx.measureText(l.text),asc=m.fontBoundingBoxAscent!==undefined?m.fontBoundingBoxAscent:fs*0.9;
  if(useA){l.chars.forEach(k=>{const a=animA[k.gi];ctx.globalAlpha=a===undefined?1:a;ctx.fillText(k.c,k.x,l.y+asc)});ctx.globalAlpha=1}
  else ctx.fillText(l.text,l.x,l.y+asc)});
 ctx.globalCompositeOperation='source-in';
 const budget=v.paused?1920*1080:liteActive('neon')?320*180:640*360;
 const scale=Math.min(Math.max(src.videoWidth/W,src.videoHeight/H),Math.sqrt(budget/(W*H)));
 const bw=Math.max(2,Math.round(W*scale)),bh=Math.max(2,Math.round(H*scale));
 const picture=glassPicture(src,fx,bw,bh);
 ctx.drawImage(picture,0,0,W,H);
 ctx.globalCompositeOperation='source-over';ctx.globalAlpha=1;
}
/* v2.0.9 — frame-paced motion blur.
   Video itself stays a native <video> element. WebGL2 blends the temporal trail
   from EVERY presented frame, rather than showing a 24-30 FPS snapshot over
   120/140 FPS gameplay. If WebGL2 is unavailable, use a bounded 2D fallback. */
const MB={el:null,id:-1,src:'',lastTime:null,lastPresented:null,filled:false,angle:-1,
          pending:false,callback:0,pixels:960*540,frames:[],w:0,h:0,
          frameAt:0,renderMs:0,quality:1,adjustAt:0,
          gpu:null,gpuDisabled:false,gpuLost:false,gpuIndex:0,stored:0,interval:0};
new ResizeObserver(([e])=>{
 const dpr=Math.min(1.3,window.devicePixelRatio||1);
 MB.pixels=clamp(e.contentRect.width*e.contentRect.height*dpr*dpr,320*180,1280*720);
}).observe($('stage'));
function resetMotionBlur(){
 MB.lastTime=null;MB.lastPresented=null;MB.filled=false;MB.frames.length=0;MB.frameAt=0;MB.firstWaitAt=0;MB.gpuIndex=0;MB.stored=0;MB.interval=0;
 const c=$('mb');if(!c)return;
 c.style.display='none';
 if(MB.gpu){
  try{const gl=MB.gpu.gl;gl.bindFramebuffer(gl.FRAMEBUFFER,null);
      gl.clearColor(0,0,0,0);gl.clear(gl.COLOR_BUFFER_BIT)}catch(_e){}
 }else if(MB.gpuDisabled){
  const ctx=c.getContext('2d');if(ctx)ctx.clearRect(0,0,c.width,c.height);
 }
}
function disconnectMotionBlur(){
 if(MB.pending&&MB.el?.cancelVideoFrameCallback){
  try{MB.el.cancelVideoFrameCallback(MB.callback)}catch(_e){}
 }
 MB.pending=false;MB.callback=0;MB.el=null;MB.id=-1;MB.src='';
 MB.quality=1;MB.renderMs=0;MB.adjustAt=0;resetMotionBlur();
}
function mbReplaceCanvas(){
 // A failed GPU context cannot be converted to a 2D context; replace only
 // this transparent overlay, not the video element or any editor controls.
 const old=$('mb'),fresh=document.createElement('canvas');
 fresh.id='mb';old.replaceWith(fresh);
 MB.gpu=null;MB.gpuDisabled=true;MB.gpuLost=false;MB.w=0;MB.h=0;
 MB.lastTime=null;MB.filled=false;MB.frames.length=0;
}
function mbInitGPU(){
 if(MB.gpuDisabled||MB.gpuLost)return false;
 if(MB.gpu)return true;
 const c=$('mb');
 let gl;
 try{gl=c.getContext('webgl2',{alpha:true,antialias:false,depth:false,stencil:false,
                                premultipliedAlpha:false,preserveDrawingBuffer:false,
                                desynchronized:true,powerPreference:'high-performance'})}catch(_e){}
 if(!gl){MB.gpuDisabled=true;return false}
 try{
  const vertex=`#version 300 es
   precision highp float;
   out vec2 uv;
   void main(){vec2 p=vec2((gl_VertexID<<1)&2,gl_VertexID&2);
    uv=p;gl_Position=vec4(p*2.0-1.0,0.0,1.0);}`;
  const fragment=`#version 300 es
   precision highp float;
   in vec2 uv;out vec4 color;
   uniform sampler2D currentFrame;
   uniform highp sampler2DArray history;
   uniform int head, capacity, used;
   uniform float shutter;
   void main(){
    vec3 now=texture(currentFrame,uv).rgb;
    vec3 sum=vec3(0.0);float total=0.0;
    for(int age=1;age<=11;age++){
     if(age>used)break;
     float weight=pow(0.76,float(age))*clamp(shutter-float(age)+1.0,0.0,1.0);
     if(weight<=0.0)break;
     int layer=(head+capacity-age)%capacity;
     vec3 old=texture(history,vec3(uv,float(layer))).rgb;
     // Keep stationary HUD and letter edges sharp. A real image change is
     // required before old pixels can contribute motion blur.
     float delta=length(old-now);
     float motion=smoothstep(0.038,0.16,delta)*(1.0-smoothstep(1.10,1.55,delta));
     weight*=motion;
     sum+=old*weight;total+=weight;
    }
    color=vec4(sum/max(total,0.000001),total/(1.0+total));
   }`;
  function shader(kind,text){
   const sh=gl.createShader(kind);gl.shaderSource(sh,text);gl.compileShader(sh);
   if(!gl.getShaderParameter(sh,gl.COMPILE_STATUS))throw Error(gl.getShaderInfoLog(sh));
   return sh;
  }
  const pr=gl.createProgram();
  gl.attachShader(pr,shader(gl.VERTEX_SHADER,vertex));
  gl.attachShader(pr,shader(gl.FRAGMENT_SHADER,fragment));
  gl.linkProgram(pr);
  if(!gl.getProgramParameter(pr,gl.LINK_STATUS))throw Error(gl.getProgramInfoLog(pr));
  gl.useProgram(pr);
  const vao=gl.createVertexArray();gl.bindVertexArray(vao);
  const frame=gl.createTexture(),history=gl.createTexture();
  for(const [target,tex] of [[gl.TEXTURE_2D,frame],[gl.TEXTURE_2D_ARRAY,history]]){
   gl.bindTexture(target,tex);
   gl.texParameteri(target,gl.TEXTURE_MIN_FILTER,gl.LINEAR);
   gl.texParameteri(target,gl.TEXTURE_MAG_FILTER,gl.LINEAR);
   gl.texParameteri(target,gl.TEXTURE_WRAP_S,gl.CLAMP_TO_EDGE);
   gl.texParameteri(target,gl.TEXTURE_WRAP_T,gl.CLAMP_TO_EDGE);
  }
  gl.disable(gl.BLEND);gl.disable(gl.DEPTH_TEST);
  gl.uniform1i(gl.getUniformLocation(pr,'currentFrame'),0);
  gl.uniform1i(gl.getUniformLocation(pr,'history'),1);
  MB.gpu={gl,pr,vao,frame,history,read:gl.createFramebuffer(),write:gl.createFramebuffer(),
          capacity:0,w:0,h:0,loc:Object.fromEntries(['head','capacity','used','shutter']
            .map(name=>[name,gl.getUniformLocation(pr,name)]))};
  c.addEventListener('webglcontextlost',e=>{e.preventDefault();mbReplaceCanvas();},{passive:false});
  c.addEventListener('webglcontextrestored',()=>{
   // Recreate textures and shader after a GPU reset.
   MB.gpu=null;MB.gpuLost=false;MB.filled=false;MB.w=0;MB.h=0;
  });
  return true;
 }catch(e){console.warn('GPU motion blur unavailable; using 2D mode',e);
            mbReplaceCanvas();return false}
}
function mbSize(el){
 const c=$('mb');
 const cpu=MB.gpuDisabled||MB.gpuLost;
 const maxPix=Math.min(MB.pixels,el.paused?1280*720:cpu?640*360:960*540);
 const budget=maxPix*(liteActive('blur')&&!el.paused?.58:1);
 const scale=Math.min(1,Math.sqrt(budget/Math.max(1,el.videoWidth*el.videoHeight)));
 const w=Math.max(2,Math.round(el.videoWidth*scale)),h=Math.max(2,Math.round(el.videoHeight*scale));
 // Match object-fit:contain: avoid stretching the blur over letterbox bars.
 const stage=c.parentElement;
 if(stage){const sw=stage.clientWidth,sh=stage.clientHeight;
  const fit=Math.min(sw/el.videoWidth,sh/el.videoHeight)||1;
  const dw=el.videoWidth*fit,dh=el.videoHeight*fit;
  c.style.width=dw+'px';c.style.height=dh+'px';
  c.style.left=(sw-dw)/2+'px';c.style.top=(sh-dh)/2+'px';
 }
 if(c.width!==w||c.height!==h){
  c.width=w;c.height=h;MB.w=w;MB.h=h;
  MB.filled=false;MB.frames.length=0;MB.lastTime=null;
  MB.stored=0;MB.gpuIndex=0;
 }
 return {c,w,h};
}
function mbShutter(stamp){
 const delta=MB.lastTime===null?0:stamp-MB.lastTime;
 if(delta>.003&&delta<.12)MB.interval=MB.interval ? .85*MB.interval+.15*delta : delta;
 const fps=MB.interval?clamp(1/MB.interval,24,240):60;
 const samples=clamp(Math.round(+S.mbSamples||6),2,12);
 const strength=(S.mbMode==='smooth'?1.18:1.0);
 return {capacity:samples-1,shutter:Math.min(samples-1,S.mbAngle/110*clamp(fps/60,.65,2.6)*strength)};
}
function mbDrawGPU(el,stamp){
 const g=MB.gpu,gl=g.gl,{c,w,h}=mbSize(el);
 const {capacity,shutter}=mbShutter(stamp);
 gl.activeTexture(gl.TEXTURE1);gl.bindTexture(gl.TEXTURE_2D_ARRAY,g.history);
 if(g.w!==w||g.h!==h||g.capacity!==capacity){
  gl.texImage3D(gl.TEXTURE_2D_ARRAY,0,gl.RGBA8,w,h,capacity,0,gl.RGBA,gl.UNSIGNED_BYTE,null);
  g.w=w;g.h=h;g.capacity=capacity;MB.stored=0;MB.gpuIndex=0;
 }
 // Capture the CURRENT frame first. The old shader drew its overlay before
 // uploading the latest frame and could appear one frame behind playback.
 gl.activeTexture(gl.TEXTURE0);gl.bindTexture(gl.TEXTURE_2D,g.frame);
 gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL,true);
 gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,gl.RGBA,gl.UNSIGNED_BYTE,el);
 gl.activeTexture(gl.TEXTURE1);gl.bindTexture(gl.TEXTURE_2D_ARRAY,g.history);
 gl.bindFramebuffer(gl.FRAMEBUFFER,null);gl.viewport(0,0,w,h);
 gl.useProgram(g.pr);gl.bindVertexArray(g.vao);
 gl.uniform1i(g.loc.head,MB.gpuIndex);gl.uniform1i(g.loc.capacity,capacity);
 gl.uniform1i(g.loc.used,MB.stored);gl.uniform1f(g.loc.shutter,shutter);
 gl.drawArrays(gl.TRIANGLES,0,3);
 gl.bindFramebuffer(gl.READ_FRAMEBUFFER,g.read);
 gl.framebufferTexture2D(gl.READ_FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.TEXTURE_2D,g.frame,0);
 gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER,g.write);
 gl.framebufferTextureLayer(gl.DRAW_FRAMEBUFFER,gl.COLOR_ATTACHMENT0,g.history,0,MB.gpuIndex);
 gl.blitFramebuffer(0,0,el.videoWidth,el.videoHeight,0,0,w,h,gl.COLOR_BUFFER_BIT,gl.LINEAR);
 gl.bindFramebuffer(gl.FRAMEBUFFER,null);
 MB.gpuIndex=(MB.gpuIndex+1)%capacity;MB.stored=Math.min(capacity,MB.stored+1);
 MB.filled=true;MB.lastTime=stamp;c.style.display='block';return true;
}
function mbDrawFallback(el,stamp){
 const {c,w,h}=mbSize(el),ctx=c.getContext('2d',{alpha:true,desynchronized:true});
 if(!ctx)return;
 const {capacity,shutter}=mbShutter(stamp);
 while(MB.frames.length>capacity)MB.frames.shift();
 const weights=MB.frames.map((_,i)=>{
  const age=MB.frames.length-i;
  return Math.pow(.76,age)*clamp(shutter-age+1,0,1);
 });
 const total=1+weights.reduce((sum,v)=>sum+v,0);
 ctx.clearRect(0,0,w,h);ctx.globalCompositeOperation='lighter';
 MB.frames.forEach((buf,i)=>{if(weights[i]){ctx.globalAlpha=weights[i]/total;ctx.drawImage(buf,0,0)}});
 ctx.globalAlpha=1;ctx.globalCompositeOperation='source-over';
 const buf=MB.frames.length===capacity?MB.frames.shift():document.createElement('canvas');
 if(buf.width!==w||buf.height!==h){buf.width=w;buf.height=h}
 buf.getContext('2d',{alpha:false}).drawImage(el,0,0,w,h);
 MB.frames.push(buf);MB.filled=true;MB.lastTime=stamp;c.style.display='block';
}
function motionBlurFrame(el,stamp){
 if(el!==MB.el||!vidLoaded||!tkVis('video')||!(+S.mbAngle>0)||el.readyState<2||el.seeking)return;
 if(!Number.isFinite(stamp))stamp=el.currentTime;
 if(MB.lastTime!==null&&Math.abs(stamp-MB.lastTime)<.0003)return;
 const delta=MB.lastTime===null?0:stamp-MB.lastTime;
 if(delta<0||delta>.3)resetMotionBlur();
 const now=performance.now();
 // Never impose a separate 30fps cadence on the blur overlay: it looks like
 // video stutter when the source is 120/140fps. Prefer fewer pixels per pass.
 // Only skip if the CPU canvas itself is severely overloaded in Lite Mode.
 if((MB.gpuDisabled||MB.gpuLost)&&liteActive('blur')&&MB.renderMs>25&&
    !el.paused&&MB.frameAt&&now-MB.frameAt<24)return;
 const begin=performance.now();
 try{
  if(!mbInitGPU())mbDrawFallback(el,stamp);
  else if(!mbDrawGPU(el,stamp))return;
 }catch(e){
  console.warn('GPU motion blur fell back to 2D',e);
  mbReplaceCanvas();mbDrawFallback(el,stamp);
 }
 MB.frameAt=now;
 const cost=performance.now()-begin;
 MB.renderMs=MB.renderMs?MB.renderMs*.86+cost*.14:cost;
 // Fixed canvas resolution avoids clearing temporal history during automatic
 // resizing, which previously flashed a sharp frame every few seconds.
}
function scheduleMotionBlur(el){
 if(MB.pending||!el?.requestVideoFrameCallback||document.hidden||el.paused)return;
 MB.pending=true;
 try{MB.callback=el.requestVideoFrameCallback((_now,info)=>{
  MB.pending=false;
  if(MB.el!==el)return;
  motionBlurFrame(el,Number.isFinite(info?.mediaTime)?info.mediaTime:el.currentTime);
  if(MB.el===el&&+S.mbAngle>0&&vidLoaded&&tkVis('video'))scheduleMotionBlur(el);
 })}catch(_e){MB.pending=false}
}
function motionBlur(){
 const v=PV,el=v.el,c=$('mb'),angle=clamp(+S.mbAngle||0,0,1080);
 if(!angle||!el||!vidLoaded||!tkVis('video')||el.readyState<2){
  if(c.style.display==='block')c.style.display='none';
  if(el)el.style.visibility='visible';
  if(MB.el)disconnectMotionBlur();
  return;
 }
 const changed=MB.id!==v.clipId||MB.el!==el||MB.src!==el.currentSrc;
 if(changed){disconnectMotionBlur();MB.id=v.clipId;MB.el=el;MB.src=el.currentSrc}
 if(angle!==MB.angle){resetMotionBlur();MB.angle=angle}
 if(el.seeking){resetMotionBlur();return}
 if(el.paused){
  // A paused video should display a clean, stable frame instead of ghosts.
  if(MB.pending&&el.cancelVideoFrameCallback){
   try{el.cancelVideoFrameCallback(MB.callback)}catch(_e){}
   MB.pending=false;MB.callback=0;
  }
  if(MB.filled)resetMotionBlur();
  return;
 }
 if(el.requestVideoFrameCallback){
  scheduleMotionBlur(el);
  // Some WebView2 versions expose requestVideoFrameCallback but stop firing
  // callbacks after fullscreen transitions, media swaps, or GPU resets.
  // Without this watchdog the blur layer stays blank indefinitely.
  const now=performance.now();
  if(!MB.frameAt && !MB.firstWaitAt)MB.firstWaitAt=now;
  if(now-(MB.frameAt||MB.firstWaitAt)>170 &&
     Number.isFinite(el.currentTime) &&
     (MB.lastTime===null||Math.abs(el.currentTime-MB.lastTime)>.009)){
   motionBlurFrame(el,el.currentTime);
  }
 }else{
  const shown=el.getVideoPlaybackQuality?.()?.totalVideoFrames;
  const frame=Number.isFinite(shown)&&shown>0?shown:Math.round(el.currentTime*60);
  if(!MB.filled||MB.lastPresented!==frame){MB.lastPresented=frame;motionBlurFrame(el,el.currentTime)}
 }
}
/* Compact 24fps sound-reactive background spectrum; peak plates fall with gravity. */
const AU={ctx:null,an:null,data:null};
const VZ={on:true,N:42,bars:new Float32Array(42),peaks:new Float32Array(42),fall:new Float32Array(42),hold:new Float32Array(42),last:0,drawn:false,reduce:matchMedia('(prefers-reduced-motion:reduce)')};
try{VZ.on=localStorage.getItem('lyricsStudioBgViz')!=='0'}catch(e){}
function hookAudio(el){
 if(!AU.ctx||!el||el._msrc||!VZ.on)return;
 try{
  const source=AU.ctx.createMediaElementSource(el);
  source.connect(AU.ctx.destination);el._msrc=source;source.connect(AU.an);
 }catch(e){console.warn('Audio spectrum:',e)}
}
function unhookAudio(el){if(el?._msrc){try{el._msrc.disconnect()}catch(e){}el._msrc=null}}
function initAudio(){
 if(!VZ.on)return;
 try{
  if(!AU.ctx){
   const C=window.AudioContext||window.webkitAudioContext;if(!C)return;
   AU.ctx=new C();AU.an=AU.ctx.createAnalyser();AU.an.fftSize=256;AU.an.smoothingTimeConstant=.76;
   AU.data=new Uint8Array(AU.an.frequencyBinCount);
  }
  if(AU.ctx.state==='suspended')AU.ctx.resume().catch(()=>{});
  VS.forEach(x=>{hookAudio(x.el);hookAudio(x.sp)});mTracks.forEach(T=>hookAudio(T.audio));
 }catch(e){console.warn('Audio spectrum:',e)}
}
function setBackgroundViz(on){
 VZ.on=on;VZ.drawn=false;VZ.last=0;VZ.bars.fill(0);VZ.peaks.fill(0);VZ.fall.fill(0);VZ.hold.fill(0);
 $('vizbg').hidden=!on;$('vizBg').checked=on;
 document.body.classList.toggle('bgviz',on);
 try{localStorage.setItem('lyricsStudioBgViz',on?'1':'0')}catch(e){}
 if(on&&(!PV.paused||mTracks.some(T=>!T.audio.paused)))initAudio();
}
$('vizBg').onchange=()=>setBackgroundViz($('vizBg').checked);
queueMicrotask(()=>setBackgroundViz(VZ.on));
PV.addEventListener('play',initAudio);
document.addEventListener('pointerdown',()=>{if(VZ.on&&AU.ctx?.state==='suspended')AU.ctx.resume().catch(()=>{})},{passive:true});
VZ.reduce.addEventListener('change',()=>{VZ.drawn=false});
window.addEventListener('resize',()=>{VZ.drawn=false});
function visual(now){
 if(!VZ.on||document.hidden||EXPORTING||liteActive('ambient'))return;
 const c=$('vizbg');
 if(!c||c.hidden||!c.clientWidth||!c.clientHeight)return;
 const playing=!!(AU.an&&AU.ctx.state==='running'&&(!PV.paused||mTracks.some(T=>!T.audio.paused)));
 if(now-VZ.last<65)return; // ambient visualization capped near 15 fps
 const dt=Math.min(.12,(now-(VZ.last||now-42))/1000);VZ.last=now;
 if(VZ.reduce.matches&&VZ.drawn)return;
 // Background does not need video-resolution pixels. Reduces GPU load on 4K displays.
 const scale=Math.min(1,1400/Math.max(1,c.clientWidth),900/Math.max(1,c.clientHeight));
 const w=Math.max(1,Math.round(c.clientWidth*scale)),h=Math.max(1,Math.round(c.clientHeight*scale));
 if(c.width!==w||c.height!==h){c.width=w;c.height=h;VZ.drawn=false}
 const ctx=c.getContext('2d');if(!ctx)return;
 ctx.clearRect(0,0,w,h);
 if(playing&&!VZ.reduce.matches)AU.an.getByteFrequencyData(AU.data);
 // Constrain the spectrum to the lower 22% of the backdrop, not the full screen.
 const floor=h*.91,maxH=Math.min(h*.22,170),slot=w/VZ.N,bw=Math.max(2,Math.min(slot*.52,14));
 const up=1-Math.exp(-dt*19),down=1-Math.exp(-dt*5.5);
 const grad=ctx.createLinearGradient(0,floor-maxH,0,floor);
 grad.addColorStop(0,'rgba(205,188,255,.39)');
 grad.addColorStop(.46,'rgba(129,106,211,.28)');
 grad.addColorStop(1,'rgba(82,64,150,.12)');
 for(let i=0;i<VZ.N;i++){
  const a=1+Math.floor(Math.pow(i/VZ.N,1.35)*95),b=Math.max(a+1,1+Math.floor(Math.pow((i+1)/VZ.N,1.35)*95));
  let level=0;
  if(playing){for(let k=a;k<b;k++)level+=AU.data[k]||0;level=Math.pow(level/(b-a)/255,1.12)}
  VZ.bars[i]+=(level-VZ.bars[i])*(level>VZ.bars[i]?up:down);
  let v=VZ.bars[i];
  let peak=VZ.peaks[i];
  if(v>=peak){peak=v;VZ.fall[i]=0;VZ.hold[i]=.11}
  else if(VZ.hold[i]>0){VZ.hold[i]=Math.max(0,VZ.hold[i]-dt)}
  else {VZ.fall[i]=Math.min(2.3,VZ.fall[i]+dt*1.65);peak=Math.max(v,peak-VZ.fall[i]*dt)}
  VZ.peaks[i]=peak;
  const rod=Math.max(1.5,v*maxH),x=i*slot+(slot-bw)/2;
  const top=floor-rod;
  // Soft rod ends with a translucent lavender body.
  ctx.fillStyle=grad;
  ctx.beginPath();ctx.roundRect(x,top,bw,rod,Math.min(bw/2,5));ctx.fill();
  if(peak>.04){
   const cy=floor-peak*maxH;
   const capW=Math.min(bw+4,16),cx=x+(bw-capW)/2;
   ctx.fillStyle='rgba(208,194,255,.41)';
   ctx.beginPath();ctx.roundRect(cx,cy-3,capW,4,2);ctx.fill();
   ctx.fillStyle='rgba(230,224,252,.14)';ctx.fillRect(cx+1,cy-4,Math.max(1,capW-2),1);
  }
 }
 // Gentle violet floor bloom, no hard spectrum box or loud neon edges.
 const light=ctx.createRadialGradient(w*.5,floor,w*.06,w*.5,floor,w*.48);
 light.addColorStop(0,'rgba(108,78,186,.075)');
 light.addColorStop(1,'rgba(108,78,186,0)');
 ctx.fillStyle=light;ctx.fillRect(0,h*.69,w,h*.31);
 VZ.drawn=true;
}
{let hb=0;const send=on=>{try{fetch('/play-state?on='+(on?1:0),{keepalive:true}).catch(()=>{})}catch(e){}};
 PV.addEventListener('play',()=>{send(true);clearInterval(hb);hb=setInterval(()=>send(true),1000)});
 PV.addEventListener('pause',()=>{clearInterval(hb);hb=0;send(false)});
 window.addEventListener('pagehide',()=>send(false))}
PV.addEventListener('seeked',()=>{resetMotionBlur();lcKey=''});
window.addEventListener('sl-lite-change',()=>{if(typeof MB!=='undefined')resetMotionBlur()});
const fmt=s=>{s=Math.max(0,s||0);return Math.floor(s/60)+':'+String(Math.floor(s%60)).padStart(2,'0')};
// A range control retains focus after clicking it, especially in fullscreen.
// Suppress clock updates only for the duration of an actual drag, not for as
// long as that element is focused; otherwise the playhead freezes visually.
let seekActive=false;
const seekControl=$('seek');
seekControl.addEventListener('pointerdown',()=>{seekActive=true});
for(const ev of ['pointerup','pointercancel','lostpointercapture','blur'])
 seekControl.addEventListener(ev,()=>{seekActive=false});
window.addEventListener('pointerup',()=>{seekActive=false});
function updateSeekTransport(){
 const v=PV;
 if(!vidLoaded||!v.duration||!Number.isFinite(v.duration))return;
 const ct=v.currentTime;
 if(!seekActive){
  const sv=Math.max(0,Math.min(1000,Math.round(ct/v.duration*1000)));
  if(sv!==+seekControl.value)seekControl.value=String(sv);
 }
 const tx=fmt(ct)+' / '+fmt(v.duration);
 if($('time').textContent!==tx)$('time').textContent=tx;
 const pt=v.paused?'Play':'Pause';
 if($('play').textContent!==pt)$('play').textContent=pt;
}
// Dedicated, cheap fullscreen transport updates. Preview effects may be slow,
// but the timeline bar must not depend on the effects redraw loop.
let fsTransportTimer=0;
function syncFullscreenTransport(){
 if(fsEl()){
  if(!fsTransportTimer)fsTransportTimer=setInterval(updateSeekTransport,50);
  updateSeekTransport();
 }else if(fsTransportTimer){clearInterval(fsTransportTimer);fsTransportTimer=0}
}

let EXPORTING=false;
function queuePreviewTick(playing){
 // Running RAF continuously while paused or exporting still wastes CPU.
 if(playing&&!EXPORTING){if(liteActive('timeline'))setTimeout(()=>requestAnimationFrame(loop),20);else requestAnimationFrame(loop);}
 else setTimeout(()=>requestAnimationFrame(loop),EXPORTING?180:55);
}
function loop(){
 const v=PV;
 const playingAny=!v.paused||mTracks.some(T=>!T.audio.paused);
 const nw0=performance.now(),budget=EXPORTING?500:playingAny?(liteActive('timeline')?40:16):110;
 if(!SCRUB&&nw0-(loop.full||0)<budget){queuePreviewTick(playingAny);return}
 loop.full=nw0;
 syncPreviewFps();
 if(vidLoaded&&v.duration){
  const ct=v.currentTime,sk=$('seek');
  if(!seekActive){const sv=Math.round(ct/v.duration*1000);if(sv!==+sk.value)sk.value=sv}
  const tx=fmt(ct)+' / '+fmt(v.duration);if(tx!==loop.tx){loop.tx=tx;$('time').textContent=tx}
  const pt=v.paused?'Play':'Pause';if(pt!==loop.pt){loop.pt=pt;$('play').textContent=pt}}
 try{syncPreviewEmpty();skipCuts();updateFade();stopPreview();updatePlayhead();tlFollow();if(!EXPORTING)motionBlur();musicSync();visual(performance.now());{const nw=performance.now(),ot=v.paused?0:v.currentTime;
  const heavyFx=(S.lneon>0||S.ledge>0);
  const gap=liteActive('timeline')?Math.max(85,heavyFx?115:85):((loop.ovCost||0)>14||MB.renderMs>22?94:(loop.ovCost||0)>8||MB.renderMs>14?65:heavyFx?48:32);
  if(v.paused?nw-(loop.ov||0)>100:((ot!==loop.ovT&&nw-(loop.ov||0)>=gap)||nw-(loop.ov||0)>Math.max(50,gap))){loop.ov=nw;loop.ovT=ot;renderOverlay();loop.ovCost=(loop.ovCost||0)*0.9+(performance.now()-nw)*0.1}}}
 catch(e){console.error(e);if(!loop.shown){loop.shown=1;$('vnote').className='note err';$('vnote').textContent='Preview problem: '+e.message}}
 queuePreviewTick(!v.paused||mTracks.some(T=>!T.audio.paused));
}
$('play').onclick=()=>{const v=PV;if(!vidLoaded)return;v.paused?v.play():v.pause()};
{let sk=0;$('seek').oninput=()=>{SCRUB++;clearTimeout(sk);sk=setTimeout(()=>{SCRUB=Math.max(0,SCRUB-1)},250);const v=PV;if(vidLoaded&&v.duration)v.currentTime=$('seek').value/1000*v.duration}}
$('vidBtn').onclick=()=>$('vidFile').click();
/* ---------- videos: every video is its own clip on the timeline ---------- */
let probed=false;
function resetVideos(){
 PV.pause();PV.reset();
 VS.forEach(x=>{unhookAudio(x.el);unhookAudio(x.sp);try{if(x.el)x.el.remove();if(x.sp)x.sp.remove();URL.revokeObjectURL(x.url)}catch(e){}delete WAVE['video_'+x.id];const wp=$('wp_video_'+x.id);if(wp)wp.remove()});
 VS.length=0;vItems=[];slows=[];selSlow=-1;selVid=-1;serverVid='';probed=false;vidLoaded=false;highlightRestore(null);syncPreviewEmpty();
 try{window._dropP=fetch('/video-drop',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({all:true})}).catch(()=>{})}catch(e){}}
function mediaMetadata(el,url){
 return new Promise((resolve,reject)=>{
  function clear(){el.removeEventListener('loadedmetadata',ready);el.removeEventListener('error',bad)}
  function bad(){clear();reject(new Error('No readable video stream in this browser.'))}
  function ready(){
   if(!Number.isFinite(el.duration)||el.duration<=0||!el.videoWidth){bad();return}
   clear();resolve({w:el.videoWidth,h:el.videoHeight,dur:el.duration});
  }
  el.addEventListener('loadedmetadata',ready);el.addEventListener('error',bad);
  if(el.dataset.cur!==url){el.dataset.cur=url;el.src=url}
  else if(el.error)bad();else if(el.readyState>=1)ready();
 });
}
async function prepareCompatibleSource(vs,att){
 $('vnote').textContent='Preparing a compatible preview of '+vs.name+'…';
 if(!att){
  await window._dropP;
  const r=await fetch('/probe',{method:'POST',body:vs.file,headers:{'X-Filename':encodeURIComponent(vs.name),'X-Vid':vs.id}});
  const info=await r.json();
  if(!r.ok)throw new Error(info.error||'Could not read this recording.');
  att={info};vs.probeResult=att;
 }
 const id=encodeURIComponent(vs.id);
 let url=att.px;
 while(!url){
  if(!VS.includes(vs))throw new Error('Import cancelled.');
  const r=await fetch('/proxy-status?id='+id);
  if(!r.ok)throw new Error('Could not read the preview status.');
  const job=await r.json();
  if(job.state==='ready'&&job.url){url=job.url;break}
  if(job.state!=='working')throw new Error('FFmpeg could not prepare a playable copy of '+vs.name+'.');
  await new Promise(resolve=>setTimeout(resolve,400));
 }
 if(!VS.includes(vs))throw new Error('Import cancelled.');
 vs.needsProxy=true;vs.pxUrl=url;vs.purl=url;
 const meta=await mediaMetadata(vs.el,url);
 const orig=att.info||{};
 return {w:orig.source_width||meta.w,h:orig.source_height||meta.h,dur:orig.source_duration||meta.dur};
}
async function openTimelineVideo(vs,att){
 VS.push(vs);
 try{
  const el=PV.ensure(vs);
  let meta;
  try{meta=await mediaMetadata(el,vs.url)}
  catch(_){meta=await prepareCompatibleSource(vs,att)}
  if(!VS.includes(vs))throw new Error('Import cancelled.');
  Object.assign(vs,meta);
  const wp=document.createElementNS('http://www.w3.org/2000/svg','path');
  wp.id='wp_video_'+vs.id;wp.setAttribute('d','');$('wdefs').appendChild(wp);
  return vs;
 }catch(e){
  const i=VS.indexOf(vs);if(i>=0)VS.splice(i,1);
  if(vs.el){unhookAudio(vs.el);vs.el.remove()}
  if(vs.file)URL.revokeObjectURL(vs.url);
  throw e;
 }
}
function loadSource(f,fixedId){
 return openTimelineVideo({id:fixedId||('v'+Date.now().toString(36)+Math.random().toString(36).slice(2,5)),name:f.name,file:f,url:URL.createObjectURL(f),hasAudio:true,probed:false,color:VCOL[VS.length%VCOL.length]});
}
function loadRemote(rec,att){
 return openTimelineVideo({id:rec.id,name:rec.name,file:null,url:att.url,remote:true,pxUrl:att.px,hasAudio:true,probed:false,color:VCOL[VS.length%VCOL.length]},att);
}
async function addVideo(f,from,first){
 const note=$('vnote');note.className='note busy';note.textContent='Loading "'+f.name+'"...';
 let vs;
 try{vs=await loadSource(f)}catch(e){note.className='note err';note.textContent=e.message;refreshExport();return null}
 if(!first)pushTl();
 const at=first?0:findSlot(vs.dur,from==null?defaultAddTime():from);
 const it={uid:++vUid,vid:vs.id,a:0,b:vs.dur,at,track:0,del:false,fi:0,fo:0};
 vItems.push(it);sortItems();selVid=it.uid;vidLoaded=true;syncPreviewEmpty();
 $('projname').textContent=(vidFile?vidFile.name:f.name)+(VS.length>1?' + '+(VS.length-1)+' more':'');
 fit();if(first)PV.currentTime=0.01;
 note.className='note';
 note.textContent=first?'':'Added "'+f.name+'" at '+fmt(at)+' on the timeline. Drag left/right to reposition, up/down to change video layers, or drag an end to trim.';
 if(first)histReset();
 refreshExport();renderAll();renderOverlay();
 probeVideo(vs);
 return it}
{let sk=0;$('seek').oninput=()=>{SCRUB++;clearTimeout(sk);sk=setTimeout(()=>{SCRUB=Math.max(0,SCRUB-1)},250);const v=PV;if(vidLoaded&&v.duration)v.currentTime=$('seek').value/1000*v.duration}}
$('vidBtn').onclick=()=>$('vidFile').click();
$('vidFile').onchange=async()=>{
 const f=$('vidFile').files[0];if(!f)return;$('vidFile').value='';
 resetVideos();vidFile=f;vidCount=1;$('vnote').className='note';
 renderAll();refreshExport();
 await addVideo(f,0,true)};
/* ---------- HQ preview: 1440p proxy; uncheck to use the full-resolution original ---------- */
let PROXY_ON=true;try{PROXY_ON=localStorage.getItem('slEnvyProxyOn')!=='0'}catch(_e){}
$('pxOn').checked=PROXY_ON;
const PXQ=new Set();
function swapSrc(el,url){      /* change a player's file but keep its position and play state */
 if(!el||el.dataset.cur===url)return;
 if(el._asleep){el.dataset.cur=url;return}
 const t=el._restorePosition??el.currentTime;el.dataset.cur=url;el._restorePosition=t;
 el.addEventListener('loadedmetadata',()=>{
  if(el.dataset.cur!==url)return;
  const target=el._restorePosition;delete el._restorePosition;
  try{el.currentTime=target}catch(e){}
  if(PV.el===el&&!PV.paused)el.play().catch(()=>{});
 },{once:true});
 el.src=url}
function applySrc(vs){
 if(!VS.includes(vs))return;
 const use=(vs.needsProxy||PROXY_ON)&&vs.pxUrl;
 const url=use||vs.url;vs.purl=use||null;
 if(!vs.needsProxy&&vs.el&&url!==vs.el.dataset.cur&&vs.pxUrl)vs.el.addEventListener('error',()=>{   /* the light copy would not play: go back to the original */
  if(vs.pxUrl){vs.pxUrl=null;vs.purl=null;swapSrc(vs.el,vs.url);swapSrc(vs.sp,vs.url)}},{once:true});
 swapSrc(vs.el,url);swapSrc(vs.sp,url)}
function useProxy(vs){if(PV.paused)applySrc(vs);else PXQ.add(vs)}      /* never swap files in the middle of playback */
PV.addEventListener('pause',()=>{if(!PXQ.size)return;const a=[...PXQ];PXQ.clear();a.forEach(applySrc)});
async function watchProxy(vs,token){
 for(let i=0;i<2400;i++){
  await new Promise(r=>setTimeout(r,i<20?800:2500));
  if(!VS.includes(vs)||(token!==undefined&&vs.pxToken!==token))return;
  let j;try{j=await(await fetch('/proxy-status?id='+encodeURIComponent(vs.id))).json()}catch(e){continue}
  if(token!==undefined&&vs.pxToken!==token)return;
  if(j.profile&&j.profile!==((liteActive('proxy'))?'lite':'hq'))return;
  if(j.state==='ready'&&j.url){vs.pxUrl=j.url;if(PROXY_ON){useProxy(vs);toast('Preview copy ready: '+vs.name)}return}
  if(j.state!=='working')return}}
async function requestProxyFor(vs){
 if(!VS.includes(vs)||!vs.probed)return;
 const token=vs.pxToken=(vs.pxToken||0)+1;
 const profile=liteActive('proxy')?'lite':'hq';
 // Never swap a playing video mid-clip. A new proxy will be used on pause.
 if(!vs.needsProxy&&vs.pxProfile&&vs.pxProfile!==profile){vs.pxUrl=null;if(PROXY_ON||vs.needsProxy)useProxy(vs)}
 vs.pxProfile=profile;
 let j;
 try{
  const r=await fetch('/proxy-mode?id='+encodeURIComponent(vs.id)+'&profile='+profile);
  if(!r.ok)return;
  j=await r.json();
 }catch(_e){return}
 if(!VS.includes(vs)||vs.pxToken!==token)return;
 if(j.state==='ready'&&j.url){vs.pxUrl=j.url;if(PROXY_ON||vs.needsProxy)useProxy(vs);return}
 if(j.state==='working')watchProxy(vs,token);
}
$('pxOn').onchange=()=>{PROXY_ON=$('pxOn').checked;try{localStorage.setItem('slEnvyProxyOn',PROXY_ON?'1':'0')}catch(_e){}VS.forEach(x=>{if(x.pxUrl)useProxy(x)})};
/* tell the user plainly whether the GPU can be used for the export */
fetch('/gpu-info').then(r=>r.json()).then(g=>{
 const n=$('estatus');if(!n)return;
 if(!g.ffmpeg){n.textContent='FFmpeg was not found, so nothing can be exported. Install it with:  winget install Gyan.FFmpeg  (then restart this app).';return}
 if(g.nvenc)n.textContent='NVIDIA GPU encoding (NVENC) is available and is used for exports; the GPU also decodes your video when it can. Tip: in Windows Task Manager > Performance > GPU, click a graph title (for example "3D") and choose "Video Encode" or "Video Decode". The default 3D graph stays near 0% because encoding runs on separate hardware.';
 else{n.textContent='NVIDIA GPU encoding is NOT available with this FFmpeg / driver, so exports run on the CPU.'+(g.why?' FFmpeg said: '+String(g.why).split('\n').filter(x=>x.trim()).slice(-2).join(' | '):'')+' (Needs a full FFmpeg build, for example winget install Gyan.FFmpeg, and an up-to-date NVIDIA driver.)';}
}).catch(()=>{});
async function probeVideo(vs,att){
 att=att||vs.probeResult;
 const a=$('acheck'),many=VS.length>1,pre=many?'"'+vs.name+'": ':'';
 if(!many){$('vidLyrics').hidden=true;a.className='note'}
 a.textContent=pre+"Checking the video's audio...";
 try{
  let j;
  if(att){j=att.info||{}}      /* the server already checked this file (and remembers it): nothing to send */
  else{const r=await fetch('/probe',{method:'POST',body:vs.file,headers:{'X-Filename':encodeURIComponent(vs.name),'X-Vid':vs.id}});
   j=await r.json();if(j.error)throw new Error(j.error)}
  vs.probed=true;vs.hasAudio=!!j.has_audio&&!j.silent;serverVid=vs.id;
  loadWave('video_'+vs.id);requestProxyFor(vs);
  const strip=new Image();
  strip.onload=()=>{if(VS.includes(vs)){vs.strip=strip.src;renderTimelineSoon('video')}};
  strip.src='/filmstrip?id='+encodeURIComponent(vs.id)+'&v='+Date.now();
  const first=!probed;probed=true;
  if(first)autoAlignAll();
  refreshExport();
  if(!j.has_audio){a.className='note';a.textContent=pre+"This video has no readable audio track, so there is no background music to get lyrics from. Use a music file instead.";return}
  if(j.silent){a.className='note';a.textContent=pre+`This video has an audio track (${fmt(j.duration)}) but it is silent.`;return}
  a.className='note';
  a.textContent=pre+`Audio found: ${fmt(j.duration)} long, sound in ${j.active_pct}% of it, average level ${j.mean_db} dB. I can't tell music from talking by sound alone, but I can transcribe it and see if there are lyrics. It uses the model and language from step 1.`;
  $('vidLyrics').hidden=false;
 }catch(e){a.className='note err';a.textContent=pre+'Could not check the audio: '+e.message}
}
$('vidLyrics').onclick=async()=>{await useVideoOf(selItem());doTranscribe(null,'','video',$('status'))};
window.addEventListener('resize',fit);

/* ---------- lyrics ---------- */
function parseSrt(txt){
 const out=[];
 txt.replace(/\r/g,'').split(/\n\s*\n/).forEach(b=>{
  const lines=b.trim().split('\n');
  const i=lines.findIndex(l=>l.includes('-->'));if(i<0)return;
  const m=lines[i].match(/(\d+):(\d+):(\d+)[,.](\d+)\s*-->\s*(\d+):(\d+):(\d+)[,.](\d+)/);if(!m)return;
  const t=(h,mi,s,ms)=>(+h)*3600+(+mi)*60+(+s)+(+ms.padEnd(3,'0').slice(0,3))/1000;
  out.push({start:t(m[1],m[2],m[3],m[4]),end:t(m[5],m[6],m[7],m[8]),text:lines.slice(i+1).join('\n')});
 });
 return out;
}
const ts=t=>{t=Math.max(0,t);const ms=Math.round(t*1000),p=(n,l=2)=>String(n).padStart(l,'0');
 return `${p(Math.floor(ms/3600000))}:${p(Math.floor(ms%3600000/60000))}:${p(Math.floor(ms%60000/1000))},${p(ms%1000,3)}`};
function toSrt(){return cues.map((c,i)=>`${i+1}\n${ts(c.start+(S.offset||0))} --> ${ts(c.end+(S.offset||0))}\n${c.text}\n`).join('\n')}
let hist=[];
var TAGS=['#c084fc','#a78bfa','#8b5cf6','#d8b4fe','#f0abfc','#e879f9','#f472b6','#fb7185'],tagKey='';
var selCues=new Set(),selAnchor=null;   /* selected caption lines (declared early: renderCues uses it) */
function pushHist(){if(typeof flush==='function')flush()}   /* kept for old call sites: closes the previous edit so the next one is its own undo step */
/* ---------- confidence meter: High | Medium | Low (only Low lines are checked online) ---------- */
const CONF_HIGH=90,CONF_MED=65;
const confLevel=v=>v==null?null:v>=CONF_HIGH?'high':v>=CONF_MED?'medium':'low';
const CHK_TXT={verified:'confirmed by published lyrics',corrected:'corrected from published lyrics',partial:'only partly found online',unmatched:'not found in published lyrics',edited:'confirmed by you',confirmed:'confirmed by you'};
function adoptConf(dst,src){if(!src)return;if(src.conf!=null)dst.conf=src.conf;if(src.chk)dst.chk=src.chk}
function passFilter(c){const f=$('confFilter').value,l=confLevel(c.conf);
 return f==='all'||(f==='review'&&!!l&&l!=='high')||(f==='low'&&l==='low')}
function badgeEl(c){
 const lv=confLevel(c.conf);if(!lv)return null;
 const d=document.createElement('div');d.className='cb '+lv;
 const n=lv==='high'?4:lv==='medium'?2:1;
 const meter='<span class="cmeter" title="Score '+c.conf+' / 100">'+[0,1,2,3].map(i=>'<i'+(i<n?' class="on"':'')+'></i>').join('')+'</span>';
 const word=lv==='high'?'High':lv==='medium'?'Medium':'Low - needs checking';
 d.innerHTML=meter+'<b></b><span></span>';
 d.querySelector('b').textContent=word;
 d.lastChild.textContent=c.chk?CHK_TXT[c.chk]:'';
 const mk=(t,tt,fn)=>{const b=document.createElement('button');b.className='sec tiny';b.textContent=t;b.title=tt;b.onclick=fn;d.appendChild(b)};
 if(lv==='low')mk('Check online','Compare this line with published lyrics',()=>verifyLines({only:[cues.indexOf(c)]}));
 if(lv!=='high')mk('Mark OK','I checked this line myself',()=>{pushHist();c.conf=100;c.chk='confirmed';renderCues()});
 return d}
function refreshBadge(c){
 const r=$('cue'+cues.indexOf(c));if(!r)return;
 const o=r.querySelector('.cb'),n=badgeEl(c);
 if(o&&n)o.replaceWith(n);else if(o)o.remove();else if(n)r.appendChild(n)}
function renderConfSummary(){
 let a=0,b=0,k=0,u=0;
 cues.forEach(c=>{const l=confLevel(c.conf);if(l==='high')a++;else if(l==='medium')b++;else if(l==='low'){k++;if(c.chk==='unmatched')u++}});
 $('confbar').hidden=!(a+b+k);
 $('confSum').textContent=`${a} high \u00b7 ${b} medium \u00b7 ${k} low`+(u?` (${u} not found online)`:'')}
$('confFilter').onchange=()=>renderCues();
function nearestSpace(s,p){let best=-1,d=1e9;for(let k=0;k<s.length;k++){if(s[k]===' '&&Math.abs(k-p)<d){d=Math.abs(k-p);best=k}}return best<0?p:best}
/* Cut = split one line in two: at the video playhead (if it is inside the line) and at the text cursor. */
function cutCue(i,caret){
 const c=cues[i],txt=c.text,off=S.offset||0;
 const ph=vidLoaded?PV.currentTime-off:NaN;
 const inside=isFinite(ph)&&ph>c.start+0.05&&ph<c.end-0.05;
 const hasCaret=caret>0&&caret<txt.length;
 let pos,t;
 if(inside){t=ph;pos=hasCaret?caret:nearestSpace(txt,Math.round(txt.length*(t-c.start)/(c.end-c.start)))}
 else{pos=hasCaret?caret:nearestSpace(txt,Math.round(txt.length/2));t=c.start+(c.end-c.start)*pos/Math.max(1,txt.length)}
 const a=txt.slice(0,pos).trim(),b=txt.slice(pos).trim();
 if(!a||!b||!(t>c.start&&t<c.end)){$('cnote').textContent='Could not cut here. Click inside the line text where you want the cut (or move the video playhead into the line) and try again.';return}
 pushHist();cues.splice(i,1,{start:c.start,end:t,text:a,v:c.v,src:c.src,tag:c.tag,conf:c.conf,chk:c.chk,o:c.o?Object.assign({},c.o):undefined},{start:t,end:c.end,text:b,v:c.v,src:c.src,tag:c.tag,conf:c.conf,chk:c.chk,o:c.o?Object.assign({},c.o):undefined});renderCues();
}
function renderCues(){
 cueTimeline=null;
 const box=$('cues');box.innerHTML='';activeIdx=-1;
 for(const q of [...selCues])if(!cues.includes(q))selCues.delete(q);
 cues.forEach((c,i)=>{
  if(!passFilter(c))return;
  const hasL=LOOKS.length>0;
  const row=document.createElement('div');row.className='cue'+(hasL?' hasl':'');row.id='cue'+i;
  {const cc=cueColor(c);if(cc){row.style.boxShadow='inset 5px 0 0 '+cc;const T=trackOf(c.src);row.title=c.tag?'Color group':'From the song: '+(T?T.name:'')}}
  row.innerHTML=`<input type="checkbox" class="pick" title="Select this line (Shift: range). Selected lines can be deleted, merged, shifted or given a look together.">
   <button class="sec go" title="Jump to this line">&#9654;</button>
   <input type="number" step="0.05" title="Start (s)"><input type="number" step="0.05" title="End (s)"><textarea rows="1"></textarea>
   ${hasL?'<select class="lk" title="Text look for this line"></select>':''}
   <button class="sec sty" title="Style this line: font, colors, animation, speed...">Aa</button>
   <button class="sec cut" title="Cut: split this line in two at the text cursor (and at the video playhead if it is inside this line)">&#9986;</button>
   <button class="sec del" title="Delete this line">&#10005;</button>`;
  const [bs,be]=row.querySelectorAll('input[type=number]'),ta=row.querySelector('textarea');
  row.querySelector('.pick').onclick=e=>pickCue(c,{ctrl:true,shift:e.shiftKey});
  bs.value=c.start.toFixed(2);be.value=c.end.toFixed(2);ta.value=c.text;
  row.querySelector('.go').onclick=()=>{if(vidLoaded){PV.currentTime=Math.max(0,c.start+(S.offset||0)+0.05)}};
  if(hasL){const sl=row.querySelector('select.lk');
   sl.innerHTML='<option value="0">Main</option>'+LOOKS.map((L,k)=>`<option value="${k+1}">Look ${k+1}</option>`).join('');
   sl.value=String(c.v||0);sl.onchange=()=>{pushHist();c.v=+sl.value;syncUndoUi();renderOverlay()}}
  row.querySelector('.cut').onclick=()=>cutCue(i,ta.selectionStart);
  row.querySelector('.del').onclick=()=>{pushHist();cues.splice(i,1);renderCues()};
  bs.oninput=()=>{c.start=parseFloat(bs.value)||0;
 cueTimeline=null;renderOverlay();renderTimeline()};
  /* when a time box is left: keep the end after the start and the lines in time order */
  const fixT=()=>{if(c.end<=c.start)c.end=+(c.start+0.3).toFixed(3);cues.sort((a,b)=>a.start-b.start);renderCues()};
  bs.onchange=fixT;be.onchange=fixT;
  const sb=row.querySelector('.sty');
  if(c.o&&Object.keys(c.o).length)sb.classList.add('mod');
  sb.onclick=()=>{const opening=openCue!==c;openCue=opening?c:null;if(opening)focusLine(c);renderCues()};
  if(openCue===c){sb.classList.add('on');row.appendChild(buildLineStyle(c,row));setTimeout(()=>row.scrollIntoView({block:'nearest'}),0)}
  be.oninput=()=>{c.end=parseFloat(be.value)||0;
 cueTimeline=null;renderOverlay();renderTimeline()};
  ta.oninput=()=>{c.text=ta.value;syncCueText(c,ta);renderOverlay()};
  {const bd=badgeEl(c);if(bd)row.appendChild(bd)}
  box.appendChild(row);
 });
 $('cnote').textContent=cues.length?`${cues.length} lines. Edit any word or time. Tick boxes (or Ctrl/Shift-click bars on the timeline) to select lines. Timing offset is in the style panel.`:'No lyrics yet. Make them in the Media tab or load an .srt.';
 syncUndoUi();paintSel();renderConfSummary();
 refreshExport();renderOverlay();try{renderTimeline()}catch(e){}
 if(typeof qCue!=='undefined'&&qCue&&!$('qedit').hidden){if(cues.includes(qCue))openQuick(qCue);else closeQuick()}
}
$('rep').onclick=()=>{
 const f=$('find').value;if(!f||!cues.length)return;
 pushHist();
 const re=new RegExp(f.replace(/[.*+?^${}()|[\]\\]/g,'\\$&'),'gi');let n=0;
 cues.forEach(c=>{c.text=c.text.replace(re,()=>{n++;return $('repl').value})});
 renderCues();$('cnote').textContent=`Replaced ${n} match${n===1?'':'es'}.`;
};
$('addLine').onclick=()=>{const off=S.offset||0;
 const t=vidLoaded?Math.max(0,PV.currentTime-off):(cues.length?cues[cues.length-1].end+0.5:0);
 pushHist();cues.push({start:t,end:t+2,text:'New line'});cues.sort((a,b)=>a.start-b.start);renderCues();
 const k=cues.findIndex(c=>c.start===t&&c.text==='New line');const ta=document.querySelector('#cue'+k+' textarea');
 if(ta){ta.scrollIntoView({block:'nearest'});ta.focus();ta.select()}};
const PLAT_INFO={
 tiktok:'TikTok: 1080x1920 (9:16), H.264 + AAC, 60 fps at most. Bitrate capped at 12 Mbps (15 at 60 fps), which is what survives its re-encode. Phone upload limit about 287 MB on iPhone. Anything above 1080p is shrunk by TikTok anyway.',
 tiktok_android:'TikTok on Android: same as TikTok, but the upload limit is about 72 MB, so the bitrate is lowered automatically for long videos. Uploading from the TikTok website allows much bigger files.',
 reels:'Instagram Reel: 1080x1920 (9:16), H.264 + AAC 128 kbps / 48 kHz, 60 fps at most, bitrate up to 25 Mbps (this uses 12 to 15). Closed GOP, 4:2:0 and the moov atom at the front are set for you.',
 story:'Instagram Story: same as a Reel, but 60 seconds per Story (longer videos get split) and a 100 MB limit, so the bitrate is capped at 10 to 12 Mbps and lowered for long videos.'};
$('xplat').onchange=()=>{
 const v=$('xplat').value,n=$('xplatnote');n.hidden=!v;n.textContent=PLAT_INFO[v]||'';
 if(!v)return;
 $('xres').value='0';$('xbr').value='1';$('xq').value='high';$('xres').disabled=$('xbr').disabled=true;
 if(['90','120','144'].includes($('xfps').value)){$('xfps').value='soft60';toast('TikTok and Instagram accept 60 fps at most, so I picked the 60 fps extra smooth look.')}};
$('xplat').addEventListener('change',()=>{if(!$('xplat').value)$('xres').disabled=$('xbr').disabled=false});
$('undo').onclick=()=>histUndo();
$('redo').onclick=()=>histRedo();
/* Tidy timings: no overlaps, every line stays up long enough, and lines that follow each other
   closely hold until the next one starts (no blank flashes). Safe to press more than once. */
$('tidy').onclick=()=>{
 if(!cues.length)return;pushHist();
 cues.sort((a,b)=>a.start-b.start);
 const MIN=0.3,HOLD=0.4;let n=0;
 for(let i=0;i<cues.length;i++){
  const c=cues[i],nx=cues[i+1];let e=c.end;
  if(e<c.start+MIN)e=c.start+MIN;
  if(nx){if(nx.start-e<HOLD)e=nx.start;if(e>nx.start)e=nx.start}
  if(e>c.start+0.05&&Math.abs(e-c.end)>0.0005){c.end=+e.toFixed(3);n++}
 }
 renderCues();$('cnote').textContent=n?`Tidied ${n} line${n===1?'':'s'}.`:'Timings already look tidy.';
};
const nudge=d=>{S.offset=+((S.offset||0)+d).toFixed(2);syncPanel();renderOverlay()};
$('nudgeM').onclick=()=>nudge(-0.05);
$('nudgeP').onclick=()=>nudge(0.05);
$('mixBtn').onclick=()=>{
 if(!cues.length)return;const n=LOOKS.length+1,mode=$('mixMode').value;
 if(mode!=='main'&&!LOOKS.length){$('cnote').textContent='Make at least one extra look first (Style tab, "+ New look"), then mix.';return}
 pushHist();let prev=-1;
 cues.forEach((c,i)=>{let v=0;
  if(mode==='alt')v=i%n;else if(mode==='pair')v=Math.floor(i/2)%n;
  else if(mode==='rand'){do{v=Math.floor(Math.random()*n)}while(n>1&&v===prev)}
  c.v=v;prev=v;if(mode==='main')delete c.o});
 renderCues();$('cnote').textContent=mode==='main'?'All lines use the main style.':'Looks mixed. Change any line with its menu.';
};
$('dlSrt').onclick=()=>{if(!cues.length)return;
 const a=document.createElement('a');a.href=URL.createObjectURL(new Blob([toSrt()],{type:'text/plain'}));
 a.download=base+'.srt';a.click()};
$('loadSrt').onclick=()=>$('srtFile').click();
$('srtFile').onchange=async()=>{const f=$('srtFile').files[0];if(!f)return;
 const c=parseSrt(await f.text());
 if(!c.length){$('status').className='err';$('status').textContent='That file has no timed lines (expected .srt).';return}
 cuesFromMusic=false;cues=c;base=f.name.replace(/\.[^.]+$/,'');$('status').className='';$('status').textContent=`Loaded ${c.length} lines from ${f.name}.`;renderCues()};

/* ---------- transcribe ---------- */
/* lines made from a video's own sound are in that video's time: move them to where the clip plays */
function mapVideoCues(list){
 const it=selItem();if(!it)return list;const off=it.at-it.a;
 return list.filter(c=>c.end>it.a&&c.start<it.b).map(c=>Object.assign({},c,{start:+(Math.max(c.start,it.a)+off).toFixed(3),end:+(Math.min(c.end,it.b)+off).toFixed(3)}))}
async function doTranscribe(body,name,source,msg){
 const fromVideo=source!=='upload';
 msg.className='note busy';$('vidLyrics').disabled=true;$('mLyrics').disabled=true;
 msg.textContent='Transcribing... the first run downloads the model, and long audio can take a few minutes.'+($('verifyOnline').checked?' Published lyrics are checked afterwards.':'');
 try{
  try{await fetch('/lyrics',{method:'POST',body:JSON.stringify({text:$('lyr').value})})}catch(e){}
  /* A full song is longer than the part used in the video: only transcribe the part that overlaps it. */
  const vd=PV.duration;
  const spanOf=T=>{   /* the part of this song (in song time) that is used in the video, or null for "all of it" */
   const trimmed=T.trimS>0.001||T.trimE!==null,useLim=$('mlimit').checked&&vidLoaded&&Number.isFinite(vd)&&vd>0;
   if(!trimmed&&!useLim)return null;
   const songEnd=Number.isFinite(T.dur)&&T.dur>0?T.dur:Infinity,end=Math.min(songEnd,T.trimE===null?songEnd:T.trimE);
   let a=Math.max(0,T.trimS),b=end;
   if(useLim){a=Math.max(a,-T.delta-0.05);b=Math.min(b,-T.delta+vd+0.05)}
   return b>a?[a,b]:false;
  };
  const hdr=(T,span)=>{const h={};if(span){h['X-From']=String(span[0]);h['X-To']=String(span[1])}
   return {...h,'X-Filename':encodeURIComponent(T?T.name:name),'X-Source':source,'X-Model':$('model').value,'X-Lang':$('lang').value,
   'X-Verify':$('verifyOnline').checked?'1':'0','X-Songs':encodeURIComponent(JSON.stringify(collectSongs())),
   'X-Vocals':$('vocals').checked?'1':'0','X-Snap':$('snap').checked?'1':'0','X-Chunk':$('chunk').value,'X-Lead':$('lead').value,'X-Prompt':encodeURIComponent($('prompt').value)}};
  if(source==='music'&&mTracks.length>1){
   /* Several songs: transcribe each one, move its lines to where the song plays, and put them all in one list. */
   const all=[],langs=[],notes=[];let folder='',done=0;
   for(let i=0;i<mTracks.length;i++){
    const T=mTracks[i],span=spanOf(T);
    if(span===false){notes.push(`Song ${i+1} (${T.name}) is not inside the video, so it was skipped. `);continue}
    msg.textContent=`Transcribing song ${i+1} of ${mTracks.length}: ${T.name}...`;
    await useTrack(i);
    const r=await fetch('/transcribe',{method:'POST',headers:hdr(T,span)});
    const j=await r.json();if(j.error)throw new Error(`Song ${i+1} (${T.name}): ${j.error}`);
    done++;folder=j.folder||folder;if(j.language&&!langs.includes(j.language))langs.push(j.language);if(j.note)notes.push(j.note);
    j.cues.forEach(c=>{c.start=+(c.start+T.delta).toFixed(3);c.end=+(c.end+T.delta).toFixed(3);c.src=T.id;all.push(c)});
   }
   if(!done)throw new Error('None of the songs overlap the video. Check their positions on the timeline.');
   if(!all.length){msg.textContent="No lyrics or speech were found in any of the songs. They may be instrumental, or the vocals may be too quiet. Try the 'Isolate vocals' option or a bigger model.";throw new Error('No lyrics found')}
   all.sort((x,y)=>x.start-y.start);
   cues=all;base=mTracks.map(T=>T.name.replace(/\.[^.]+$/,'')).join(' + ').slice(0,80);
   cuesFromMusic=true;cuesTrack=null;renderCues();
   msg.textContent=notes.join(' ')+` Done. ${cues.length} lines from ${done} songs, language: ${langs.join(', ')||'?'}. Saved copies to ${folder}. Check them in the Lyrics tab.`;
   if(msg===$('status'))setLeftTab('lyrics');
   msg.classList.remove('busy');$('vidLyrics').disabled=false;$('mLyrics').disabled=false;return;
  }
  const lim={};
  if(source==='music'&&curT()){
   const span=spanOf(curT());
   if(span){lim['X-From']=String(span[0]);lim['X-To']=String(span[1]);msg.textContent=`Transcribing only the part of the song the video uses (${fmt(span[0])} - ${fmt(span[1])})...`}
   else if(span===false){msg.className='note err';msg.textContent='The music offset places the selected video beyond the end of the song. Adjust the music Offset and try again.';throw new Error('Music and video do not overlap at the current offset.')}}
  const r=await fetch('/transcribe',{method:'POST',body:body,headers:{...lim,
   'X-Filename':encodeURIComponent(name),'X-Source':source,'X-Model':$('model').value,'X-Lang':$('lang').value,
   'X-Verify':$('verifyOnline').checked?'1':'0','X-Songs':encodeURIComponent(JSON.stringify(collectSongs())),
   'X-Vocals':$('vocals').checked?'1':'0','X-Snap':$('snap').checked?'1':'0','X-Chunk':$('chunk').value,'X-Lead':$('lead').value,'X-Prompt':encodeURIComponent($('prompt').value)}});
  const j=await r.json();if(j.error)throw new Error(j.error);
  if(!j.cues.length){
   msg.textContent="No lyrics or speech were found in the audio. It may be instrumental, or the vocals may be too quiet. Try the 'Isolate vocals' option or a bigger model.";
  }else{
   cues=j.cues;base=j.base;
   if(source==='music'){cuesFromMusic=true;cuesTrack=curT()?curT().id:null;if(musDelta)cues.forEach(c=>{c.start=+(c.start+musDelta).toFixed(3);c.end=+(c.end+musDelta).toFixed(3)});if(cuesTrack)cues.forEach(c=>{c.src=cuesTrack})}
   else{cuesFromMusic=false;cues=mapVideoCues(cues)}
   renderCues();
   msg.textContent=(j.note||'')+`Done. ${cues.length} lines, language: ${j.language}. Saved a copy to ${j.folder}. Check them in the Lyrics tab.`;
   if(msg===$('status'))setLeftTab('lyrics');
  }
 }catch(e){msg.className=fromVideo?'note err':'err';msg.textContent='Error: '+e.message}
 msg.classList.remove('busy');$('vidLyrics').disabled=false;$('mLyrics').disabled=false;
}

let onlineLyricResults=[];
$('lySearchBtn').onclick=async()=>{
 const title=$('lySearchTitle').value.trim(),artist=$('lySearchArtist').value.trim(),note=$('lySearchNote'),box=$('lySearchResults');
 if(!title&&!artist){note.className='note err';note.textContent='Enter a song title or artist first.';return}
 $('lySearchBtn').disabled=true;note.className='note busy';note.textContent='Searching LRCLIB...';box.replaceChildren();
 try{
  const url='/lyrics-search?'+new URLSearchParams({title,artist}).toString();
  const r=await fetch(url,{cache:'no-store'}),j=await r.json();if(!r.ok||j.error)throw new Error(j.error||'Search failed');
  onlineLyricResults=j.results||[];
  if(!onlineLyricResults.length){note.className='note';note.textContent='No matches found. Try a more exact title or artist name.';return}
  note.className='note';note.textContent=`Found ${onlineLyricResults.length} possible match(es). Choose the exact recording before comparing.`;
  onlineLyricResults.forEach((item,i)=>{
   const card=document.createElement('div');card.className='span2';card.style.cssText='border:1px solid var(--line);border-radius:8px;padding:8px;display:flex;gap:8px;align-items:center;justify-content:space-between';
   const info=document.createElement('div');info.style.minWidth='0';
   const strong=document.createElement('strong');strong.textContent=item.trackName||'Unknown track';info.appendChild(strong);
   const meta=document.createElement('div');meta.className='note';meta.style.margin='3px 0 0';meta.textContent=[item.artistName,item.albumName,item.duration?Math.round(item.duration)+' sec':''].filter(Boolean).join(' · ');info.appendChild(meta);
   const btn=document.createElement('button');btn.className='sec tiny';btn.textContent='Compare & correct';btn.disabled=!(item.plainLyrics||item.syncedLyrics);
   const add=document.createElement('button');add.className='sec tiny';add.textContent='+ Add song';add.disabled=btn.disabled;
   add.title='Keep the lyrics already loaded and add this song too (for a video with two songs)';
   const run=async(append)=>{
    const lyrics=item.plainLyrics||String(item.syncedLyrics||'').replace(/^\[\d{1,3}:\d{2}(?:[.:]\d+)?\]\s?/gm,'').trim();
    if(!lyrics){note.className='note err';note.textContent='This entry has no usable lyric text.';return}
    let text=lyrics;
    if(append){const cur=$('lyr').value.trim();text=(cur&&!cur.includes(lyrics.slice(0,80)))?cur+'\n=====\n'+lyrics:(cur||lyrics)}
    $('lyr').value=text;
    if(!cues.length){await fetch('/lyrics',{method:'POST',body:JSON.stringify({text})});note.className='note';note.textContent='Lyrics loaded for comparison. Generate or load timed lyrics, then click Compare & correct again.';return}
    btn.disabled=add.disabled=true;note.className='note busy';note.textContent='Comparing words and correcting likely transcription errors...';
    try{
     const rr=await fetch('/lyrics',{method:'POST',body:JSON.stringify({text,cues:cues.map(c=>({start:c.start,end:c.end,text:c.text,conf:c.conf}))})});
     const out=await rr.json();if(!rr.ok||out.error)throw new Error(out.error||'Comparison failed');
     pushHist();out.cues.forEach((n,k)=>{if(cues[k]){cues[k].text=n.text;adoptConf(cues[k],n)}});renderCues();
     note.className='note';note.textContent=`Compared with ${append?'all loaded songs, including ':''}“${item.trackName}” by ${item.artistName}. Corrected ${out.fixed} word(s); ${out.missed} reference lyric word(s) did not match. Please review the result: the online source may be wrong or use a different version.`;
     setLeftTab('lyrics');
    }catch(e){note.className='note err';note.textContent='Comparison failed: '+e.message}
    finally{btn.disabled=add.disabled=false}
   };
   btn.onclick=()=>run(false);add.onclick=()=>run(true);
   const bx=document.createElement('div');bx.style.cssText='display:flex;gap:6px;flex:none';bx.append(btn,add);
   card.append(info,bx);box.appendChild(card);
  });
 }catch(e){note.className='note err';note.textContent=e.message}
 finally{$('lySearchBtn').disabled=false}
};

function collectSongs(){
 const out=[],t=$('lySearchTitle').value.trim(),a=$('lySearchArtist').value.trim();
 if(t||a)out.push({title:t,artist:a});
 document.querySelectorAll('#songExtra .fgrid').forEach(r=>{
  const t2=r.querySelector('.xs-title').value.trim(),a2=r.querySelector('.xs-artist').value.trim();
  if(t2||a2)out.push({title:t2,artist:a2})});
 return out.slice(0,4);
}
$('songAdd').onclick=()=>{
 if(document.querySelectorAll('#songExtra .fgrid').length>=3)return;
 const d=document.createElement('div');d.className='fgrid';d.style.marginTop='6px';
 d.innerHTML='<label>Song title<input class="xs-title" placeholder="Another song in the video"></label><label>Artist<input class="xs-artist" placeholder="Artist name"></label>';
 const rm=document.createElement('button');rm.className='sec tiny span2';rm.textContent='Remove this song';rm.onclick=()=>d.remove();
 d.appendChild(rm);$('songExtra').appendChild(d);d.querySelector('.xs-title').focus();
};
/* opts.only = [line indexes] checks just those lines, opts.all checks every line, default = lines rated Low */
async function verifyLines(opts){
 opts=opts||{};
 const n=$('cnote'),b=$('verifyOnlineBtn');if(!cues.length){n.textContent='There are no lines to check yet.';return}
 b.disabled=true;n.className='note busy';n.textContent='Searching published lyrics and checking the lines...';
 try{
  const body=Object.assign({songs:collectSongs(),text:$('lyr').value,cues:cues.map(c=>({start:c.start,end:c.end,text:c.text,conf:c.conf==null?null:c.conf}))},
   opts.only?{only:opts.only}:opts.all?{all:true}:{});
  const r=await fetch('/verify',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(body)});
  const j=await r.json();if(!r.ok||j.error)throw new Error(j.error||'Verification failed');
  pushHist();j.cues.forEach((x,i)=>{if(cues[i]){cues[i].text=x.text;adoptConf(cues[i],x)}});renderCues();
  n.className='note';n.textContent=`${j.note}${j.checked?j.checked+' line(s) checked, ':''}${j.fixed} word(s) corrected. Ctrl+Z undoes it.`;
 }catch(e){n.className='note err';n.textContent='Could not verify: '+e.message}
 b.disabled=false;
}
$('verifyOnlineBtn').onclick=e=>verifyLines({all:!!e.shiftKey});
$('lyrFix').onclick=async()=>{
 const m=$('lyrMsg');
 if(!$('lyr').value.trim()){m.className='note err';m.textContent='Paste the lyrics above first.';return}
 if(!cues.length){m.className='note err';m.textContent='There are no lines to check yet.';return}
 m.className='note busy';m.textContent='Checking...';
 try{
  const r=await fetch('/lyrics',{method:'POST',body:JSON.stringify({text:$('lyr').value,cues:cues.map(c=>({start:c.start,end:c.end,text:c.text,conf:c.conf}))})});
  const j=await r.json();if(j.error)throw new Error(j.error);
  j.cues.forEach((n,i)=>{if(cues[i]){cues[i].text=n.text;adoptConf(cues[i],n)}});
  renderCues();m.className='note';m.textContent=`${j.fixed} word(s) corrected. ${j.missed} lyric word(s) had no match.`;
 }catch(e){m.className='note err';m.textContent='Error: '+e.message}
};

/* ---------- export ---------- */
function refreshExport(){
 const needCues=$('xmode').value==='lyrics';
 const ok=(!needCues||cues.length)&&vidFile&&vidLoaded&&!$('export').dataset.busy;$('export').disabled=$('renderPreview').disabled=!ok;
 const nameEl=$('xname');
 if(nameEl&&vidFile){
  const desired=vidFile.name.replace(/\.[^.]+$/,'')+(needCues?'_lyrics':'_clean');
  if(!nameEl.dataset.userEdited||nameEl.value===nameEl.dataset.autoValue||!nameEl.value.trim()){
   nameEl.value=desired;nameEl.dataset.autoValue=desired;delete nameEl.dataset.userEdited;
  }
 }
 if(!ok&&!$('export').dataset.busy)$('estatus').textContent=(needCues&&!cues.length)?'Needs lyrics first (or switch to "Video without lyrics").':'Choose a video in the Media tab.';
}
$('xmode').onchange=refreshExport;
$('xname').addEventListener('input',()=>{
 if($('xname').value===$('xname').dataset.autoValue)delete $('xname').dataset.userEdited;
 else $('xname').dataset.userEdited='1';
});
let exportCancelRequested=false;
$('cancelExport').onclick=async()=>{
 if(exportCancelRequested)return;
 exportCancelRequested=true;
 const b=$('cancelExport');b.disabled=true;b.textContent='Cancelling...';
 $('estatus').textContent='Cancelling export...';
 try{await fetch('/cancel',{method:'POST',cache:'no-store'})}catch(e){}
};
$('exportReviewClose').onclick=()=>$('exportReview').close();
$('exportReview').addEventListener('close',()=>{
 const video=$('exportReviewVideo');video.pause();video.removeAttribute('src');video.load();
});
$('export').onclick=()=>renderExport(false);
$('renderPreview').onclick=()=>renderExport(true);
async function renderExport(preview){
 const v=PV,es=$('estatus'),btn=$('export');
 if(!vidFile||btn.dataset.busy||Q.running)return;
 const withLyrics=$('xmode').value==='lyrics'&&tkVis('text'),useFx=$('xfx').checked,useEdits=$('xedit').checked;
 /* Ask where to save FIRST (browsers only allow the save dialog right after a click). */
 let handle=null;
 const fallbackName=vidFile.name.replace(/\.[^.]+$/,'')+(withLyrics?'_lyrics':'_clean');
 const rawName=($('xname').value||'').trim()||fallbackName;
 const exportBase=rawName.replace(/\.mp4$/i,'').replace(/[<>:"/\\|?*\x00-\x1f]/g,'_').replace(/[. ]+$/,'').slice(0,120)||fallbackName;
 const suggested=exportBase+'.mp4';
 if(!preview&&window.showSaveFilePicker){
  try{handle=await window.showSaveFilePicker({suggestedName:suggested,types:[{description:'MP4 video',accept:{'video/mp4':['.mp4']}}]})}
  catch(e){if(e.name==='AbortError')return;handle=null}
 }
 exportCancelRequested=false;
 btn.disabled=$('renderPreview').disabled=true;btn.dataset.busy='1';
 if(preview)PV.pause();$('cancelExport').hidden=false;$('cancelExport').disabled=false;$('cancelExport').textContent='Cancel export';es.className='note';
 const pr=$('eprog'),pf=$('epfill');pr.hidden=false;pf.style.width='0%';
 es.textContent='Preparing...';
 let timer=null;
 try{
  const br=await fetch('/begin-export',{method:'POST',cache:'no-store'});
  const bj=await br.json();if(!br.ok||bj.error)throw new Error(bj.error||'Could not start export.');
  if(exportCancelRequested)throw new Error('Export cancelled.');
  if(!tkVis('video'))throw new Error('The Video track is hidden. Show it (eye button in the track bar) to export the picture.');
  {const wait=VS.filter(x=>!x.probed&&vItems.some(i=>i.vid===x.id));if(wait.length)throw new Error('Still sending "'+wait[0].name+'" to the editor. Wait a moment and try again.')}
  if(useEdits)await Promise.all(layers.map(L=>upl[L.uid]));
  if(exportCancelRequested)throw new Error('Export cancelled.');
  let r=await fetch('/state',{method:'POST',headers:{'Content-Type':'application/json'},
   body:JSON.stringify({cues:cues.map(c=>({start:c.start,end:c.end,text:c.text,ov:ovOf(c),kf:KF.textTracks(c)})),style:S,width:v.videoWidth,height:v.videoHeight,duration:fullDuration(),endAt:playDuration(),
    images:tkImages().map(L=>({id:srv[L.uid],start:L.start,end:L.end,x:L.x,y:L.y,size:L.size,opacity:L.opacity,rot:L.rot,fade:L.fade,blur:L.blur||0,glow:L.glow||0,glowColor:L.glowColor||'#a855f7',kf:L.kf})),
    vitems:vItems.map(i=>{const f=itFade(i);return{uid:i.uid,vid:i.vid,a:i.a,b:i.b,at:i.at,track:videoTrack(i),fi:f[0],fo:f[1],mute:!!i.mute||tkMuted('video')}}),
    slowMode:$('slMode')?$('slMode').value:'flow',
    slows:slows.map(x=>({start:x.start,end:x.end,speed:x.speed})),
    cuts:visibleCutRanges(),adjusts:tkAdjusts(),
    music:musLoaded?{mode:$('mmode').value,tracks:mTracks.map(T=>{const f=trFade(T);return{id:T.id,delta:T.delta,vol:(tkVis('audio')&&!tkMuted('audio'))?T.vol:0,trimS:T.trimS,trimE:T.trimE,fi:f[0],fo:f[1],dur:T.dur}})}:{mode:'off'}})});
  let j=await r.json();if(j.error)throw new Error(j.error);
  if(exportCancelRequested)throw new Error('Export cancelled.');
  const t0=Date.now();
  timer=setInterval(async()=>{try{
   const p=await(await fetch('/progress',{cache:'no-store'})).json();
   const f=Math.max(0,Math.min(1,p.frac||0)),el=(Date.now()-t0)/1000;
   pf.style.width=(f*100).toFixed(1)+'%';
   es.textContent=`${p.stage||'Rendering'}... ${Math.floor(f*100)}%`+(el>3?` - ${fmt(el)} elapsed`:'')+(f>0.04&&f<0.99?`, about ${fmt(el*(1-f)/f)} left`:'');
  }catch(e){}},500);
  if(exportCancelRequested)throw new Error('Export cancelled.');
  EXPORTING=true;
  r=await fetch('/export',{method:'POST',body:null,headers:{'X-Filename':encodeURIComponent(vidFile.name),'X-Output-Name':encodeURIComponent(exportBase),'X-Render-Preview':preview?'1':'0','X-Saved':'1','X-Lyrics':withLyrics?'1':'0','X-Effects':useFx?'1':'0','X-Edits':useEdits?'1':'0','X-Encoder':$('xenc').value,'X-Quality':$('xq').value,'X-OutHeight':$('xres').value,'X-Bitrate':$('xbr').value,'X-Platform':$('xplat').value,'X-Fps':$('xfps').value}});
  j=await r.json();if(j.error)throw new Error(j.error);
  if(exportCancelRequested)throw new Error('Export cancelled.');
  clearInterval(timer);pf.style.width='100%';$('cancelExport').hidden=true;
  const url='/file?path='+encodeURIComponent(j.path);
  if(preview){
   const dialog=$('exportReview'),video=$('exportReviewVideo'),save=$('exportReviewSave');
   video.src=url;save.href=url;save.download=suggested;
   es.textContent='Export preview ready.'+(j.warning?' '+j.warning:'');
   dialog.showModal();
  }else if(handle){
   es.textContent='Saving to the place you chose...';
   const fr=await fetch(url);if(!fr.ok)throw new Error('Could not read the rendered file.');
   const w=await handle.createWritable();await fr.body.pipeTo(w);
   es.textContent=`Done! Saved as ${handle.name} where you chose. (A copy is also in ${j.path}) Encoded with ${j.encoder}.${j.warning?' WARNING: '+j.warning:''}`;
  }else{
   const a=document.createElement('a');a.href=url+'&dl=1';a.download=suggested;document.body.appendChild(a);a.click();a.remove();
   es.textContent=`Done! Downloaded ${suggested} (the browser uses your Downloads folder or asks where to save, depending on settings). A copy is also in ${j.path}. Encoded with ${j.encoder}.${j.warning?' WARNING: '+j.warning:''}`;
  }
 }catch(e){
  const cancelled=exportCancelRequested||/cancel/i.test(e.message||'');
  es.className=cancelled?'note':'note err';es.textContent=cancelled?'Export cancelled.':'Error: '+e.message;
  pr.hidden=true;pf.style.width='0%';
 }
 EXPORTING=false; clearInterval(timer);es.classList.remove('busy');delete btn.dataset.busy;
 $('cancelExport').hidden=true;$('cancelExport').disabled=false;$('cancelExport').textContent='Cancel export';
 exportCancelRequested=false;refreshExport();
}


/* ---------- cuts and images (timeline) ---------- */
let layers=[],selLayer=-1,uidN=0,tlHist=[],lastCur=-2,selVid=-1;
/* ---------- tracks: Video / Audio / Text / Images / Adjust ----------
   Each track can be hidden, locked, muted (video + audio) and moved up or down. The existing lanes (video clips with
   slow-mo, songs, lyric lines, image bars) are unchanged; this layer only decides what is shown, what can be edited,
   what is heard and what goes into the export. The Adjust track is new. */
const TK_KINDS=[['video','Video','Video clips and slow-mo'],['audio','Audio','Songs'],['text','Lyrics','Lyric lines'],['image','Images','Image overlays'],['adjust','Adjust','Colour, hue and blur over the picture']];
const tkFresh=()=>{const o={};TK_KINDS.forEach(([k])=>{o[k]={vis:true,lock:false,mute:false}});return o};
let tkOrder=TK_KINDS.map(k=>k[0]),tkSt=tkFresh(),tkSig='';
let adjusts=[],adUid=0,selAdj=-1;
const tkName=k=>(TK_KINDS.find(x=>x[0]===k)||[0,k])[1];
const tkLocked=k=>!!(tkSt[k]&&tkSt[k].lock),tkVis=k=>!(tkSt[k]&&tkSt[k].vis===false),tkMuted=k=>!!(tkSt[k]&&tkSt[k].mute);
function tkSet(o){   /* restore from a saved state; projects made before tracks existed simply get the defaults */
 const base=tkFresh(),ids=Object.keys(base);
 const ord=(o&&Array.isArray(o.order)?o.order:[]).filter((k,i,a)=>base[k]&&a.indexOf(k)===i);
 ids.forEach(k=>{if(!ord.includes(k))ord.push(k)});
 const st=(o&&o.st)||{};
 ids.forEach(k=>{const x=st[k]||{};base[k]={vis:x.vis!==false,lock:!!x.lock,mute:!!x.mute}});
 tkOrder=ord;tkSt=base;tkSig=''}
function tkGuard(kind,fn,alt){return function(){
 if(tkLocked(kind)){if(alt)return alt.apply(this,arguments);toast('The '+tkName(kind)+' track is locked. Open Tracks to unlock it.');return}
 return fn.apply(this,arguments)}}
function adjSane(a){return{uid:+a.uid||++adUid,start:Math.max(0,+a.start||0),end:Math.max(0,+a.end||0),bri:+a.bri||0,con:a.con==null?100:+a.con,sat:a.sat==null?100:+a.sat,hue:+a.hue||0,blur:+a.blur||0}}
function tkAdjusts(){return tkVis('adjust')?adjusts.filter(a=>a.end>a.start).map(a=>({start:a.start,end:a.end,bri:a.bri,con:a.con,sat:a.sat,hue:a.hue,blur:a.blur})):[]}
function tkImages(){return tkVis('image')?layers:[]}
/* the preview version of the Adjust track: CSS filters for the adjustments under the playhead */
function adjCss(t,sc){
 if(!adjusts.length||!tkVis('adjust'))return '';
 let f='';
 for(const a of adjusts){if(t>=a.start&&t<a.end){
  if(a.blur>0)f+=` blur(${(a.blur*sc).toFixed(2)}px)`;
  f+=` saturate(${a.sat/100}) contrast(${a.con/100}) brightness(${1+a.bri/100})`;
  if(a.hue)f+=` hue-rotate(${a.hue}deg)`}}
 return f}
function adjTxt(a){const p=[];if(a.bri)p.push('bri '+a.bri);if(a.con!==100)p.push('con '+a.con);if(a.sat!==100)p.push('sat '+a.sat);if(a.hue)p.push('hue '+a.hue);if(a.blur)p.push('blur '+a.blur);return p.length?' ('+p.join(', ')+')':''}
function addAdjust(at){
 const d=tlExt();if(!d){toast('Choose a video first.');return}
 if(tkLocked('adjust')){toast('The Adjust track is locked. Unlock it to add an adjustment.');return}
 const s=clamp(at==null?(PV.currentTime||0):at,0,Math.max(0,d-0.5)),e=Math.min(d,s+Math.min(5,Math.max(0.5,d-s)));
 if(!(e>s+0.05)){toast('There is no room for an adjustment here.');return}
 pushTl();
 const a={uid:++adUid,start:+s.toFixed(3),end:+e.toFixed(3),bri:0,con:100,sat:100,hue:0,blur:0};
 adjusts.push(a);selAdj=a.uid;
 if(!tkVis('adjust'))toast('The Adjust track is hidden, so this adjustment is not shown or exported.');
 renderAll();renderOverlay()}
function removeAdjust(a){pushTl();adjusts=adjusts.filter(x=>x!==a);if(selAdj===a.uid)selAdj=-1;renderAll();renderOverlay()}
function renderAdjLane(d){
 const row=$('rowAdj'),ln=$('laneAdj');ln.innerHTML='';row.style.display=d&&adjusts.length?'flex':'none';
 if(!d||!adjusts.length){syncAdjUi();return}
 adjusts.forEach((a,i)=>{
  let s0,e0;
  const bar=laneBar(ln,d,'adj'+(a.uid===selAdj?' sel':''),a.start,a.end,'Adjust '+(i+1)+adjTxt(a),{
   kind:'adjust',items:[a],read:()=>[a.start,a.end],
   start:()=>{selAdj=a.uid;pushTl();s0=a.start;e0=a.end},
   move:(mode,dt)=>{
    if(mode==='move'){const len=e0-s0,ns=clamp(s0+dt,0,Math.max(0,d-len));a.start=+ns.toFixed(3);a.end=+(ns+len).toFixed(3)}
    else if(mode==='l')a.start=+clamp(s0+dt,0,e0-0.1).toFixed(3);
    else a.end=+clamp(e0+dt,s0+0.1,d).toFixed(3);
    renderTimelineSoon();renderOverlay()},
   end:()=>{renderAll();renderOverlay()}});
  if(bar)bar.oncontextmenu=ev=>{ev.preventDefault();ev.stopPropagation();selAdj=a.uid;if(tkLocked('adjust')){toast('The Adjust track is locked.');return}
   if(confirm('Remove adjustment '+(i+1)+'?'))removeAdjust(a);else renderAll()}});
 ln.onpointerdown=ev=>{if(ev.target===ln)scrub(ev)};
 ln.ondblclick=ev=>{if(ev.target===ln)addAdjust(laneTime(ev))};
 syncAdjUi()}
const ADJ_CTL=[['bri','Brightness',-100,100,1],['con','Contrast %',0,200,1],['sat','Saturation %',0,300,1],['hue','Hue (deg)',-180,180,1],['blur','Blur',0,40,0.5]];
function syncAdjUi(){
 const box=$('adjbar'),a=adjusts.find(x=>x.uid===selAdj);
 if(!a){box.hidden=true;box.textContent='';box.dataset.uid='';return}
 const cur=()=>adjusts.find(x=>x.uid===selAdj);
 if(box.dataset.uid!==String(a.uid)){   /* built once per selected bar, so dragging a slider is never interrupted by a redraw */
  box.dataset.uid=String(a.uid);box.textContent='';
  const hd=document.createElement('strong');hd.textContent='Adjustment';
  hd.title='Shown in the preview while the playhead is inside the bar. Applies to the video picture.';box.appendChild(hd);
  ADJ_CTL.forEach(([k,lab,mn,mx,st])=>{
   const l=document.createElement('label'),inp=document.createElement('input'),out=document.createElement('output');
   l.append(lab+' ');inp.type='range';inp.min=mn;inp.max=mx;inp.step=st;inp.dataset.k=k;l.append(inp,out);box.appendChild(l);
   inp.onpointerdown=()=>pushTl();inp.onfocus=()=>pushTl();
   inp.oninput=()=>{const c=cur();if(!c||tkLocked('adjust'))return;c[k]=parseFloat(inp.value);out.textContent=c[k];renderOverlay();renderTimelineSoon()}});
  [['start','Start'],['end','End']].forEach(([k,lab])=>{
   const l=document.createElement('label'),inp=document.createElement('input');
   l.append(lab+' ');inp.type='number';inp.step='0.1';inp.min='0';inp.dataset.k=k;l.appendChild(inp);box.appendChild(l);
   inp.onfocus=()=>pushTl();
   inp.onchange=()=>{const c=cur(),x=parseFloat(inp.value);if(!c||isNaN(x)||tkLocked('adjust'))return;const d=tlExt()||x;
    if(k==='start')c.start=+clamp(x,0,c.end-0.1).toFixed(3);else c.end=+clamp(x,c.start+0.1,Math.max(d,c.start+0.1)).toFixed(3);
    renderAll();renderOverlay()}});
  const rs=document.createElement('button');rs.className='sec tiny';rs.textContent='Reset look';
  rs.onclick=()=>{const c=cur();if(!c)return;pushTl();c.bri=0;c.con=100;c.sat=100;c.hue=0;c.blur=0;renderAll();renderOverlay()};
  const rm=document.createElement('button');rm.className='sec tiny';rm.textContent='Remove';
  rm.onclick=()=>{const c=cur();if(c)removeAdjust(c)};
  box.append(rs,rm)}
 box.hidden=false;const lk=tkLocked('adjust');
 box.querySelectorAll('input').forEach(inp=>{const k=inp.dataset.k;inp.disabled=lk;
  if(document.activeElement!==inp)inp.value=(k==='start'||k==='end')?(+a[k]).toFixed(2):a[k];
  const o=inp.parentNode.querySelector('output');if(o)o.textContent=a[k]});
 box.querySelectorAll('button').forEach(b=>{b.disabled=lk})}
/* the track bar: one card per track with move up / down, show / hide, lock and (video, audio) mute */
function tkAfter(){tkSig='';renderAll();renderOverlay()}
function tkToggle(k,prop){pushTl();tkSt[k][prop]=!tkSt[k][prop];tkAfter()}
function tkMove(k,dir){const i=tkOrder.indexOf(k),j=i+dir;if(j<0||j>=tkOrder.length)return;pushTl();[tkOrder[i],tkOrder[j]]=[tkOrder[j],tkOrder[i]];tkAfter()}
function renderTrackUi(){
 const bar=$('trkbar');if(!bar)return;
 const sig=JSON.stringify([tkOrder,tkSt]);if(sig===tkSig)return;tkSig=sig;
 const tl=$('tl'),end=$('snapGuide');
 tkOrder.forEach(k=>{const w=$('trk_'+k);if(w)tl.insertBefore(w,end)});
 TK_KINDS.forEach(([k])=>{const w=$('trk_'+k);if(w){w.classList.toggle('off',!tkVis(k));w.classList.toggle('locked',tkLocked(k))}});
 document.body.classList.toggle('tk-hide-video',!tkVis('video'));
 document.body.classList.toggle('tk-hide-text',!tkVis('text'));
 bar.textContent='';
 tkOrder.forEach((k,i)=>{
  const c=document.createElement('div');c.className='tkc'+(tkVis(k)?'':' off');c.dataset.trk=k;
  const n=document.createElement('span');n.className='tn';n.textContent=tkName(k);n.title=(TK_KINDS.find(x=>x[0]===k)||[])[2]||'';c.appendChild(n);
  const mk=(txt,title,on,fn,dis,cls)=>{const b=document.createElement('button');b.type='button';b.className='sec tiny '+(cls||'')+(on?' on':'');b.textContent=txt;b.title=title;
   b.setAttribute('aria-label',title);b.disabled=!!dis;b.onclick=()=>{fn();const card=bar.querySelector('[data-trk="'+k+'"]');(card?.querySelector('.'+cls+':not(:disabled)')||card?.querySelector('.tk-vis'))?.focus()};c.appendChild(b);return b};
  mk('\u2191','Move the '+tkName(k)+' track up',false,()=>tkMove(k,-1),i===0,'tk-up');
  mk('\u2193','Move the '+tkName(k)+' track down',false,()=>tkMove(k,1),i===tkOrder.length-1,'tk-down');
  mk(tkVis(k)?'\u{1F441}':'\u2715',tkVis(k)?'Hide the '+tkName(k)+' track (it is not shown, heard or exported)':'Show the '+tkName(k)+' track',!tkVis(k),()=>tkToggle(k,'vis'),false,'tk-vis');
  mk(tkLocked(k)?'\u{1F512}':'\u{1F513}',tkLocked(k)?'Unlock the '+tkName(k)+' track':'Lock the '+tkName(k)+' track so it cannot be edited',tkLocked(k),()=>tkToggle(k,'lock'),false,'tk-lock');
  if(k==='video'||k==='audio')mk(tkMuted(k)?'\u{1F507}':'\u{1F50A}',tkMuted(k)?'Unmute the '+tkName(k)+' track':'Mute the '+tkName(k)+' track (silent in the preview and the export)',tkMuted(k),()=>tkToggle(k,'mute'),false,'tk-mute');
  bar.appendChild(c)})}

const srv={},upl={},imgEls={};
const clamp=(x,a,b)=>Math.max(a,Math.min(b,x));

const emptyHighlights=()=>({ranges:[],marks:[],scope:'timeline',sensitivity:50,before:3,after:3});
let highlights=emptyHighlights(),highlightJob=null,highlightRenderKey='';
const highlightRoots=i=>i.hlRoots||[i.uid];
const highlightMatch=(item,record)=>item.vid===record.vid&&highlightRoots(item).includes(record.root);
function highlightRestore(raw){
 const defaults=emptyHighlights(),value=raw||{};
 highlights={...defaults};
 for(const key of ['sensitivity','before','after']){
  if(Number.isFinite(value[key]))highlights[key]=clamp(value[key],0,key==='sensitivity'?100:30);
 }
 if(value.scope==='clip')highlights.scope='clip';
 for(const key of ['ranges','marks']){
  if(!Array.isArray(value[key]))continue;
  highlights[key]=value[key].slice(0,512).filter(x=>x&&typeof x.vid==='string'&&Number.isInteger(x.root)&&
   (key==='ranges'?Number.isFinite(x.a)&&Number.isFinite(x.b)&&x.b>x.a:
    Number.isFinite(x.t)&&Number.isFinite(x.score)));
 }
 $('hlScope').value=highlights.scope;
 $('hlSensitivity').value=highlights.sensitivity;
 $('hlSensitivityValue').textContent=highlights.sensitivity;
 $('hlBefore').value=highlights.before;
 $('hlAfter').value=highlights.after;
}
function highlightItems(){
 const items=vItems.filter(it=>!it.del);
 if(highlights.scope==='timeline')return items;
 const item=vItems.find(it=>it.uid===selVid)||vItems[curClip()];
 return item&&!item.del?[item]:[];
}
function placedHighlights(){
 return highlights.marks.flatMap(mark=>{
  const item=vItems.find(it=>highlightMatch(it,mark)&&it.a<=mark.t&&mark.t<it.b);
  return item?[{mark,t:item.at+mark.t-item.a,cut:!!item.del}]:[];
 }).sort((a,b)=>a.t-b.t);
}
function renderHighlights(d=tlExt()){
 const placed=placedHighlights();
 const key=JSON.stringify([d,placed]);
 if(key===highlightRenderKey)return;
 highlightRenderKey=key;
 const markers=$('hlMarkers'),list=$('hlResults');
 markers.replaceChildren();list.replaceChildren();
 for(const {mark,t} of placed){
  const label=timecode(t)+' · '+mark.score+'/100';
  const jump=()=>{PV.currentTime=t;openHighlights()};
  const marker=document.createElement('button');marker.type='button';marker.className='hl-marker';
  marker.classList.toggle('discarded',mark.keep===false);marker.title=label;marker.setAttribute('aria-label','Highlight '+label);
  marker.onpointerdown=event=>event.stopPropagation();
  marker.style.left=(t/d*100)+'%';marker.onclick=jump;markers.appendChild(marker);
  const row=document.createElement('div');row.className='row';
  const button=document.createElement('button');button.type='button';button.className='sec tiny';
  button.textContent=label;button.onclick=()=>{PV.currentTime=t};
  const labelEl=document.createElement('label');labelEl.className='chk';
  const keep=document.createElement('input');keep.type='checkbox';keep.checked=mark.keep!==false;
  keep.setAttribute('aria-label','Keep highlight at '+timecode(t));
  keep.onchange=()=>{pushTl();mark.keep=keep.checked;marker.classList.toggle('discarded',!keep.checked);flush()};
  labelEl.append(keep,'Keep');row.append(button,labelEl);list.appendChild(row);
 }
 if(!placed.length)list.textContent='No highlights to review.';
}
function openHighlights(){
 revealWorkspace('media');
 const panel=$('hlPanel');panel.hidden=false;
 renderHighlights();
 panel.scrollIntoView({block:'nearest'});
}
function highlightStatus(message){$('hlStatus').textContent=message}
async function highlightRequest(url, body){
 const options=body===undefined?{}:{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(body)};
 const response=await fetch(url,options),result=await response.json();
 if(!response.ok)throw new Error(result.error||'Highlight analysis failed.');
 return result;
}
function highlightScanClips(items){
 return items.map(it=>({vid:it.vid,roots:highlightRoots(it),at:it.at,a:it.a,b:it.b,
  slow:slowPieces(it).map(p=>[p.a,p.b,p.k])}));
}
async function findHighlights(){
 if(highlightJob)return;
 const items=highlightItems();
 if(!items.length){highlightStatus('Select a video clip, or choose Whole timeline.');return}
 if(items.some(unprobed)){highlightStatus('Wait for the video to finish loading.');return}
 const clips=highlightScanClips(items),sensitivity=highlights.sensitivity;
 const signature=JSON.stringify([highlightScanClips(vItems),vItems.map(it=>it.del)]);
 const job={id:null,cancelling:false};highlightJob=job;
 $('hlAnalyze').disabled=true;$('hlCancel').hidden=false;$('hlCancel').disabled=true;
 highlightStatus('Starting analysis…');
 try{
  const start=await highlightRequest('/highlights',{clips,sensitivity});job.id=start.id;$('hlCancel').disabled=false;
  let result;
  do{
   await new Promise(resolve=>setTimeout(resolve,300));
   result=await highlightRequest('/highlights?id='+encodeURIComponent(job.id));
   if(result.state==='running'&&!job.cancelling)highlightStatus('Analyzing… '+Math.round(result.progress*100)+'%');
  }while(result.state==='running');
  if(job.cancelling||result.state==='cancelled'){highlightStatus('Analysis cancelled.');return}
  if(result.state==='error')throw new Error(result.error);
  if(signature!==JSON.stringify([highlightScanClips(vItems),vItems.map(it=>it.del)])){
   highlightStatus('The timeline changed while scanning. Analyze again.');return;
  }
  pushTl();
  const ranges=clips.flatMap(({vid,roots,a,b})=>roots.map(root=>({vid,root,a,b})));
  // A joined clip may have several ancestors. Anchor its new markers to the first one.
  highlights.marks=result.markers.map(([i,t,score])=>({vid:clips[i].vid,root:clips[i].roots[0],t,score,keep:true}));
  highlights.ranges=ranges;
  renderHighlights();flush();
  highlightStatus(highlights.marks.length+' highlight'+(highlights.marks.length===1?'':'s')+' found.');
 }catch(error){highlightStatus(error.message||'Could not analyze this video.')}
 finally{highlightJob=null;$('hlAnalyze').disabled=false;$('hlCancel').hidden=true}
}
function mergeHighlightRanges(ranges){
 const out=[];
 for(const [a,b] of ranges.filter(([a,b])=>b>a).sort((x,y)=>x[0]-y[0])){
  const prev=out[out.length-1];
  if(prev&&a<=prev[1]+1e-6)prev[1]=Math.max(prev[1],b);
  else out.push([a,b]);
 }
 return out;
}
function highlightCutPlan(items,scope,keep){
 const plan=[];
 for(const item of items.filter(it=>!it.del)){
  const end=itEnd(item),toTime=t=>item.at+t-item.a;
  const inspected=mergeHighlightRanges(scope.filter(r=>highlightMatch(item,r))
   .map(r=>[Math.max(item.at,toTime(r.a)),Math.min(end,toTime(r.b))]));
  const remove=[];
  for(const [a,b] of inspected){
   let start=a;
   for(const [s,e] of keep){
    if(e<=start)continue;
    if(s>=b)break;
    if(s>start)remove.push([start,s]);
    start=Math.max(start,e);
   }
   if(start<b)remove.push([start,b]);
  }
  if(!remove.length)continue;
  const edges=[item.at,...remove.flat().filter(t=>t>item.at+1e-6&&t<end-1e-6),end];
  const parts=edges.slice(1).map((right,i)=>{
   const mid=(edges[i]+right)/2;
   return {end:right,cut:remove.some(([a,b])=>a<=mid&&mid<b)};
  });
  plan.push({item,parts});
 }
 return plan;
}
function cutToHighlights(){
 openHighlights();
 if(tkLocked('video')){highlightStatus('Unlock the Video track before cutting.');return}
 const keep=mergeHighlightRanges(placedHighlights().filter(({mark,cut})=>mark.keep!==false&&!cut)
  .map(({t})=>[t-highlights.before,t+highlights.after]));
 if(!keep.length){highlightStatus('Keep at least one highlight and enter a nonzero padding.');return}
 const plan=highlightCutPlan(vItems,highlights.ranges,keep);
 if(!plan.length){highlightStatus('There is nothing else to cut in the analyzed clips.');return}
 for(const {item,parts} of plan){
  let start=item.at;
  for(const part of parts){
   if(part.end-start<=0.020001){highlightStatus('A cut would leave a piece shorter than 0.02 seconds. Adjust the padding.');return}
   start=part.end;
  }
  if(parts.slice(0,-1).some(p=>slowPieces(item).some(s=>p.end-item.at>s.a+1e-6))){
   highlightStatus('A cut would change footage in a slow-motion clip. Remove the overlapping slow-motion region before applying these cuts.');return;
  }
 }
 const edited=new Set(plan.map(p=>p.item));
 if(!vItems.some(i=>!i.del&&!edited.has(i))&&!plan.some(p=>p.parts.some(part=>!part.cut))){
  highlightStatus('Those cuts would remove all uncut footage. Keep another highlight.');return;
 }
 pushTl();
 for(const {item,parts} of plan){
  let piece=item;
  for(const [index,part] of parts.entries()){
   const next=index+1<parts.length?splitAt(piece,part.end):null;
   if(part.cut)piece.del=true;
   piece=next;
  }
 }
 renderAll();flush();
 highlightStatus('Highlight cuts applied. Undo reverses them together.');
}
$('hlFind').onclick=openHighlights;
$('hlReview').onclick=openHighlights;
$('hlCut').onclick=cutToHighlights;
$('hlApply').onclick=cutToHighlights;
$('hlAnalyze').onclick=findHighlights;
$('hlCancel').onclick=async()=>{
 const job=highlightJob;if(!job?.id)return;
 job.cancelling=true;$('hlCancel').disabled=true;
 highlightStatus('Cancelling…');
 try{await highlightRequest('/highlights-cancel',{id:job.id})}
 catch(error){if(highlightJob===job){job.cancelling=false;$('hlCancel').disabled=false;highlightStatus(error.message)}}
};
for(const [id,key] of [['hlScope','scope'],['hlSensitivity','sensitivity'],['hlBefore','before'],['hlAfter','after']]){
 $(id).onchange=()=>{
  pushTl();
  highlights[key]=key==='scope'?$(id).value:clamp($(id).valueAsNumber||0,0,key==='sensitivity'?100:30);
  $(id).value=highlights[key];flush();
 };
}
$('hlSensitivity').oninput=()=>$('hlSensitivityValue').textContent=$('hlSensitivity').value;


function pushTl(){if(typeof flush==='function')flush()}
/* the clip under the playhead (-1 in empty space) */
function curClip(){const t=PV.currentTime||0,active=topVideoAt(t),i=active?vItems.indexOf(active):-1;
 return(i<0&&vItems.length&&t>=vdur()-1e-6&&playDuration()<=vdur()+1e-6)?vItems.length-1:i}

function listen(mv,up){
 const end=()=>{window.removeEventListener('pointermove',mv);window.removeEventListener('pointerup',end);if(up)up()};
 window.addEventListener('pointermove',mv);window.addEventListener('pointerup',end);
}
function timeAtX(x,d=tlExt()){
 const r=tlBounds();return r.width?(x-r.left)/r.width*d:0;
}
function laneTime(e){return clamp(timeAtX(e.clientX),0,tlExt())}
let timelineDragging=false;
function timelinePointer(e,move,end,autoPan=true){
 if(timelineDragging)return;
 e.preventDefault();timelineDragging=true;
 const sc=$('tlscroll'),id=e.pointerId;
 let last=e,dirty=false,active=false,frame=0,previous=performance.now();
 const update=now=>{
  const elapsed=Math.min(32,now-previous);previous=now;
  if(autoPan&&active){
   const r=sc.getBoundingClientRect(),left=r.left+tlRuler().offsetLeft,right=r.left+sc.clientWidth;
   const y=last.clientY;
   if(y>=r.top-30&&y<=r.bottom+30&&right>left+56){
    const faster=clamp((last.clientX-right+28)/28,0,1),slower=clamp((left+28-last.clientX)/28,0,1);
    const start=sc.scrollLeft;sc.scrollLeft+=(faster-slower)*elapsed*.8;
    dirty ||= sc.scrollLeft!==start;
   }
  }
  if(dirty){dirty=false;move(last)}
  frame=requestAnimationFrame(update);
 };
 const pointerMove=ev=>{
  if(ev.pointerId!==id)return;
  last=ev;dirty=true;active ||= Math.abs(ev.clientX-e.clientX)>=3;
 };
 const finish=ev=>{
  if(ev.type!=='blur'&&ev.pointerId!==id)return;
  cancelAnimationFrame(frame);
  window.removeEventListener('pointermove',pointerMove);
  window.removeEventListener('pointerup',finish);
  window.removeEventListener('pointercancel',finish);
  window.removeEventListener('blur',finish);
  if(dirty)move(last);
  timelineDragging=false;if(end)end();
 };
 frame=requestAnimationFrame(update);
 window.addEventListener('pointermove',pointerMove);
 window.addEventListener('pointerup',finish);
 window.addEventListener('pointercancel',finish);
 window.addEventListener('blur',finish);
}
let SCRUB=0;
function positionPlayhead(t,d){
 const ratio=d?clamp(t/d,0,1):0;
 $('tl').style.setProperty('--at',ratio);
 $('tlOverview').style.setProperty('--overview-time',ratio*100+'%');
 const stamp=timecode(t);
 if($('tlTime').textContent!==stamp){
  $('tlTime').textContent=stamp;
  tlRuler().setAttribute('aria-valuenow',String(Math.round(t*100)/100));
  tlRuler().setAttribute('aria-valuetext',stamp);
 }
}
function scrub(e){
 if(e.button!==0||!vdur()||timelineDragging)return;
 const seek=ev=>{const d=playDuration(),want=Math.min(laneTime(ev),d);PV.currentTime=want;positionPlayhead(want,tlExt())};
 SCRUB++;seek(e);timelinePointer(e,seek,()=>{SCRUB--});
}
function setSnapGuide(t,d){
 const guide=$('snapGuide');guide.hidden=t===null;
 if(t!==null)guide.style.setProperty('--at',clamp(t/d,0,1));
}
function snapTargets(kind,excluded){
 const targets=kind==='video'?[]:[0,PV.currentTime],skip=new Set(excluded);
 const edges=(item,a,b)=>{if(!skip.has(item))targets.push(a,b)};
 vItems.forEach(it=>edges(it,it.at,itEnd(it)));
 if(kind==='video')return [...new Set(targets.filter(t=>Number.isFinite(t)&&t>=0&&t<=tlExt()))].sort((a,b)=>a-b);
 mTracks.forEach(t=>edges(t,t.delta+t.trimS,t.delta+(t.trimE??t.dur)));
 slows.forEach(s=>edges(s,s.start,s.end));
 adjusts.forEach(a=>edges(a,a.start,a.end));
 layers.forEach(l=>edges(l,l.start,l.end));
 if(kind==='lyrics'){
  const offset=S.offset||0;cues.forEach(c=>edges(c,c.start+offset,c.end+offset));
 }
 return [...new Set(targets.filter(t=>Number.isFinite(t)&&t>=0&&t<=tlExt()))].sort((a,b)=>a-b);
}
function snapDelta(edges,delta,limits,targets,d,includeGrid=true){
 let best=null,dist=limits;
 const check=(edge,t)=>{
  const diff=t-edge;
  if(t>=0&&t<=d&&Math.abs(diff)<=dist){best={delta:delta+diff,time:t};dist=Math.abs(diff)}
 };
 for(const edge of edges){
  const t=edge+delta;let lo=0,hi=targets.length;
  while(lo<hi){const mid=(lo+hi)>>1;if(targets[mid]<t)lo=mid+1;else hi=mid}
  if(lo<targets.length)check(t,targets[lo]);
  if(lo>0)check(t,targets[lo-1]);
  if(includeGrid)check(t,Math.round(t/majorStep)*majorStep);
 }
 return best;
}
const dragEdges=(mode,bounds)=>mode==='l'?[bounds[0]]:mode==='r'?[bounds[1]]:bounds;
function dragTimelineBar(e,mode,d,kind,excluded,read,move,end){
 const x0=e.clientX,y0=e.clientY,t0=timeAtX(x0,d),edges=dragEdges(mode,read()),targets=snapTargets(kind,excluded);
 let moved=false;
 timelinePointer(e,ev=>{
  const distance=kind==='video'&&mode==='move'?Math.hypot(ev.clientX-x0,ev.clientY-y0):Math.abs(ev.clientX-x0);
  if(!moved&&distance<3)return;
  moved=true;
  const delta=timeAtX(ev.clientX,d)-t0,threshold=(kind==='lyrics'?6:8)*d/(tlRuler().clientWidth||1);
  const hit=(kind==='video'||snapEnabled)&&!ev.altKey?snapDelta(edges,delta,threshold,targets,d,kind!=='video'):null;
  move(hit?hit.delta:delta,ev);
  const landed=hit&&dragEdges(mode,read()).some(t=>Math.abs(t-hit.time)<=.0011);
  setSnapGuide(landed?hit.time:null,d);
 },()=>{
  setSnapGuide(null,d);end(moved);
  if(moved)pushTl();
 });
}
function dragBar(e,i,mode){
 if(e.button!==0||timelineDragging)return;
 e.stopPropagation();selLayer=i;pushTl();
 const L=layers[i],d=tlExt(),s0=L.start,e0=L.end,len=e0-s0;
 dragTimelineBar(e,mode,d,'image',[L],()=>[L.start,L.end],dt=>{
  if(mode==='move'){L.start=clamp(s0+dt,0,Math.max(0,d-len));L.end=L.start+len}
  else if(mode==='l')L.start=clamp(s0+dt,0,e0-0.1);
  else L.end=clamp(e0+dt,s0+0.1,d);
  renderTimelineSoon();renderOverlay();
 },moved=>{if(!moved)setRightTab('image');renderAll()});
}
function renderAll(){renderTimeline();renderProps();renderAnim()}
/* A draggable bar on a lane: mode 'move' / 'l' / 'r'. get() and set() read and write seconds. */
function addFadeUI(bar,lane,st,en,d,fi,fo,set,select){
 // Fade positions are in the *visible clip's* local coordinates, not the whole
 // ruler. This also works when the start/end of a music clip are offscreen.
 const s=clamp(st,0,d),e=clamp(en,0,d),vis=e-s,full=en-st;
 if(vis<=0||full<=0)return;
 const px=t=>clamp((t-s)/vis,0,1)*100;
 ['fi','fo'].forEach(kind=>{
  let value=kind==='fi'?fi:fo;
  const f=document.createElement('div');f.className='fd '+(kind==='fi'?'i':'o');
  f.innerHTML=kind==='fi'
   ?'<svg viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true"><polygon points="0,0 100,0 100,0 0,100" fill="rgba(0,0,0,.43)"/><line x1="0" y1="100" x2="100" y2="0" stroke="#f1edff" stroke-width="1.7" vector-effect="non-scaling-stroke"/></svg>'
   :'<svg viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true"><polygon points="0,0 100,0 100,100 0,0" fill="rgba(0,0,0,.43)"/><line x1="0" y1="0" x2="100" y2="100" stroke="#f1edff" stroke-width="1.7" vector-effect="non-scaling-stroke"/></svg>';
  const h=document.createElement('div');h.className='fh';
  h.style.transform='translate(-50%,-50%)';
  function paint(v){
   value=clamp(v,0,full);
   const edge=kind==='fi'?st+value:en-value;
   const point=px(edge);
   const start=kind==='fi'?px(st):point;
   const end=kind==='fi'?point:px(en);
   f.style.left=start+'%';f.style.width=Math.max(0,end-start)+'%';
   f.hidden=value<.002||end<=start+.01;
   h.style.left='clamp(10px, '+point+'%, calc(100% - 10px))';
   h.classList.toggle('set',value>.001);
   h.title=(kind==='fi'?'Fade in':'Fade out')+': '+value.toFixed(2)+' s. Drag to change.';
  }
  paint(value);
  h.onpointerdown=ev=>{
   if(ev.button!==0||timelineDragging)return;
   ev.stopPropagation();const track=lane.closest('.trk');
   if(track&&tkLocked(track.dataset.trk)){scrub(ev);return}
   if(select)select();
   pushTl();const x0=ev.clientX,startValue=value,rect=bar.getBoundingClientRect();
   const secPerPixel=vis/Math.max(1,rect.width);
   let moved=false;VFREEZE=d;
   timelinePointer(ev,m=>{
    if(!moved&&Math.abs(m.clientX-x0)<3)return;
    moved=true;
    const delta=(m.clientX-x0)*secPerPixel;
    const requested=Math.max(0,startValue+(kind==='fi'?delta:-delta));
    const actual=set(kind,requested);
    // Paint the clamped value, so overlapping fade regions cannot be shown.
    paint(Number.isFinite(actual)?actual:requested);
    syncFadeUi();updateFade();
   },()=>{VFREEZE=0;if(moved)renderTimeline()},false);
  };
  bar.append(f,h);
 });
}
function laneBar(lane,d,cls,startT,endT,label,drag){
 if(endT<=0||startT>=d||endT<=startT)return null;
 const s=clamp(startT,0,d),e=clamp(endT,0,d),bar=document.createElement('div');
 bar.className='bar '+cls;bar.style.left=s/d*100+'%';bar.style.width=(e-s)/d*100+'%';
 const mus=drag.kind==='audio',l=mus||startT>=0,r=mus||endT<=d;
 bar.innerHTML=(l?'<span class="h l"></span>':'')+(r?'<span class="h r"></span>':'');
 const tx=document.createElement('span');tx.className='clip-label';tx.textContent=label;
 bar.appendChild(tx);bar.title=label+'  ·  '+timecode(startT)+'–'+timecode(endT);
 bar.onpointerdown=ev=>{
  if(ev.button!==0||timelineDragging)return;
  ev.stopPropagation();
  const tk=lane.closest('.trk');if(tk&&tkLocked(tk.dataset.trk)){scrub(ev);return}
  const mode=ev.target.classList.contains('l')?'l':ev.target.classList.contains('r')?'r':'move';
  const mods={shift:ev.shiftKey,ctrl:ev.ctrlKey||ev.metaKey};
  drag.start(mode,mods);
  const items=typeof drag.items==='function'?drag.items():drag.items;
  dragTimelineBar(ev,mode,d,drag.kind,items,drag.read,dt=>drag.move(mode,dt),moved=>drag.end(moved,mode,mods));
 };
 lane.appendChild(bar);return bar;
}
const TCOL=['#8b5cf6','#a78bfa','#c084fc','#e879f9','#d8b4fe','#f0abfc','#fb7185','#f59e0b'];   /* one color per song; its bar and the lines made from it share it */
let tcN=0;
const VCOL=['124,75,192','47,127,214','214,112,47','47,166,106','192,69,124','168,162,47'];            /* one color per video */
const trackOf=id=>mTracks.find(t=>t.id===id)||null;
const cueColor=c=>{if(c&&c.tag)return c.tag;const T=c&&c.src?trackOf(c.src):null;return T?T.color:null};
const secs=x=>(x<10?x.toFixed(1):Math.round(x))+' s';
/* ----- video clips: neighbours, moving, trimming, gaps ----- */
const vNb=it=>{const peers=vItems.filter(x=>x!==it&&videoTrack(x)===videoTrack(it)).sort((a,b)=>a.at-b.at);return{prev:[...peers].reverse().find(x=>itEnd(x)<=it.at+1e-6)||null,next:peers.find(x=>x.at>=itEnd(it)-1e-6)||null}};
/* two clips that were split from one video and still touch: dragging between them moves the cut point */
const adjSame=(p,n)=>!!(p&&n&&videoTrack(p)===videoTrack(n)&&p.vid===n.vid&&Math.abs(p.b-n.a)<0.002&&Math.abs(itEnd(p)-n.at)<0.002);
function joinClips(a,b){
 const roots=[...new Set([...highlightRoots(a),...highlightRoots(b)])];
 if(roots.length>1)a.hlRoots=roots;
 a.b=b.b;a.fo=b.fo||0;a.del=a.del&&b.del;
}
function splitAt(it,t){const sc=it.a+(t-it.at),n={uid:++vUid,vid:it.vid,a:sc,b:it.b,at:t,track:videoTrack(it),del:it.del,fi:0,fo:it.fo||0,mute:!!it.mute,hlRoots:highlightRoots(it)};it.b=sc;it.fo=0;vItems.push(n);sortItems();return n}
/* earliest start >= from where a clip of this length fits without touching another clip */
function findSlot(len,from){
 sortItems();let st=Math.max(0,from);
 for(const it of vItems){if(itEnd(it)<=st+1e-6)continue;if(it.at>=st+len-1e-6)break;st=Math.max(st,itEnd(it))}
 return st}
function defaultAddTime(){
 const t=PV.currentTime||0,e=vdur();
 if(!vItems.length)return 0;
 if(t>=e-0.01)return e;
 return vItems.some(c=>t>=c.at-1e-6&&t<itEnd(c)-1e-6)?e:t}   /* in empty space: right there; on a clip: after the last one */
function videoTrackFromDrag(startTrack,deltaY){
 const travel=videoLaneHeight-VIDEO_BAR_HEIGHT-8;
 return clamp(startTrack+deltaY*7/travel,0,7);
}
function vDown(ev,it){
 if(ev.button!==0||timelineDragging)return;
 ev.stopPropagation();
 const mode=ev.target.classList.contains('l')?'l':ev.target.classList.contains('r')?'r':'move';
 const d=tlExt(),o={at:it.at,a:it.a,b:it.b,track:videoTrack(it)},dur=vsOf(it.vid)?.dur||1e9,y0=ev.clientY;
 const len=o.b-o.a;
 selVid=it.uid;useVideoOf(it);pushTl();VFREEZE=d;
 dragTimelineBar(ev,mode,d,'video',[it],()=>[it.at,itEnd(it)],(dt,pointer)=>{
  if(mode==='move'){
   it.track=videoTrackFromDrag(o.track,pointer.clientY-y0);
   it.at=clamp(o.at+dt,0,Math.max(0,d-len));
   sortItems();
  }else if(mode==='l'){
   const {prev}=vNb(it);
   if(adjSame(prev,it)){const sc=clamp(o.a+dt,prev.a+0.1,o.b-0.1);prev.b=sc;it.a=sc;it.at=prev.at+(sc-prev.a)}
   else{const room=prev?o.at-itEnd(prev):o.at,da=clamp(dt,Math.max(-room,-o.a),o.b-0.1-o.a);it.a=o.a+da;it.at=o.at+da}
  }else{
   const {next}=vNb(it),end0=o.at+len;
   if(adjSame(it,next)){const sc=clamp(o.b+dt,o.a+0.1,next.b-0.1);it.b=sc;next.a=sc;next.at=it.at+(sc-it.a)}
   else{const room=next?next.at-end0:d-end0,db=clamp(dt,0.1-len,Math.min(dur-o.b,room));it.b=o.b+db}
  }
  renderTimelineSoon('video');
 },moved=>{
  VFREEZE=0;
  if(!moved)PV.currentTime=Math.min(laneTime(ev),vdur());
  sortItems();renderAll();renderOverlay();
 });
}
/* shift the clips after a gap left (Shift: also the songs, lyric lines and images that start after it) */
function closeGap(a,b,all){
 const g=b-a;if(g<=0.001)return;pushTl();
 vItems.forEach(i=>{if(i.at>=b-1e-6)i.at=Math.max(0,+(i.at-g).toFixed(3))});
 if(all){const off=S.offset||0;
  mTracks.forEach(T=>{if(T.delta+T.trimS>=b-1e-6)T.delta=+(T.delta-g).toFixed(3)});
  cues.forEach(c=>{if(c.start+off>=b-1e-6){c.start=+(c.start-g).toFixed(3);c.end=+(c.end-g).toFixed(3)}});
  layers.forEach(L=>{if(L.start>=b-1e-6){L.start=+(L.start-g).toFixed(3);L.end=+(L.end-g).toFixed(3)}});
  slows.forEach(x=>{if(x.start>=b-1e-6){x.start=+(x.start-g).toFixed(3);x.end=+(x.end-g).toFixed(3)}})}
 sortItems();renderAll();renderOverlay();if(all&&cues.length)renderCues();
 toast('Gap closed ('+secs(g)+')'+(all?': music, lyrics and images moved too':''))}
function insertGap(t,g){
 pushTl();
 const c=vItems.find(i=>t>i.at+0.05&&t<itEnd(i)-0.05);if(c)splitAt(c,t);
 vItems.forEach(i=>{if(i.at>=t-1e-6)i.at=+(i.at+g).toFixed(3)});
 sortItems();renderTimeline();toast(secs(g)+' of empty space added')}
function removeItem(it,close){
 pushTl();const k=vItems.indexOf(it);if(k<0)return;
 vItems.splice(k,1);
 if(close)vItems.forEach(i=>{if(i.at>=it.at)i.at=Math.max(0,+(i.at-itLen(it)).toFixed(3))});
 if(selVid===it.uid)selVid=-1;
 if(!vItems.length){vidLoaded=false;PV.pause();PV.reset()}
 sortItems();renderAll();renderOverlay();refreshExport()}
let serverVid='';
async function useVideoOf(it){
 const vs=it&&vsOf(it.vid);if(!vs||!vs.probed||serverVid===vs.id)return;
 serverVid=vs.id;
 try{await fetch('/video-use',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({id:vs.id})})}catch(e){}}
const selItem=()=>vItems.find(i=>i.uid===selVid)||vItems[0]||null;
let addAt=null;
function openVidMenu(ev,cx){
 const m=$('mmenu');m.innerHTML='';
 const add=(txt,fn)=>{const b=document.createElement('button');b.type='button';b.textContent=txt;b.onclick=()=>{closeMusMenu();fn()};m.appendChild(b)};
 const t=cx.t;
 if(cx.it){const it=cx.it;selVid=it.uid;
  if(t>it.at+0.05&&t<itEnd(it)-0.05)add('Split here ('+fmt(t)+')',()=>{pushTl();splitAt(it,t);renderTimeline()});
  add(it.del?'Bring this clip back':'Cut this clip out',()=>{pushTl();it.del=!it.del;renderTimeline()});
  add(it.mute?"Bring back this clip's own sound":"Split the audio from this clip (own track)",()=>{if(it.mute){pushTl();it.mute=false;renderTimeline()}else detachAudio(it)});
  add(it.mute?'Unmute this clip':'Mute this clip',()=>{pushTl();it.mute=!it.mute;renderTimeline()});
  add("Match the music to this video's sound",async()=>{await useVideoOf(it);autoAlignAll(it)});
  add('Fade in 1 second',()=>{pushTl();setItFade(it,'fi',1);renderTimeline()});
  add('Fade out 1 second',()=>{pushTl();setItFade(it,'fo',1);renderTimeline()});
  if((it.fi||0)>0||(it.fo||0)>0)add('Remove fades',()=>{pushTl();it.fi=0;it.fo=0;renderTimeline()});
  add('Insert 5 seconds of empty space here',()=>insertGap(clamp(t,it.at,itEnd(it)),5));
  add('Remove this clip (leave a gap)',()=>removeItem(it,false));
  add('Remove this clip and close the gap',()=>removeItem(it,true))}
 else if(cx.gap){const[a,b]=cx.gap;
  add('Close this gap ('+secs(b-a)+')',()=>closeGap(a,b,false));
  add('Close this gap and move music, lyrics and images too',()=>closeGap(a,b,true));
  add('Add a video here...',()=>{addAt=a;$('vidAddFile').click()})}
 else{
  add('Add a video here...',()=>{addAt=t;$('vidAddFile').click()});
  add('Insert 5 seconds of empty space here',()=>insertGap(t,5))}
 m.hidden=false;
 m.style.left=Math.max(4,Math.min(ev.clientX,window.innerWidth-m.offsetWidth-8))+'px';
 m.style.top=Math.max(4,Math.min(ev.clientY,window.innerHeight-m.offsetHeight-8))+'px'}
function renderVideoLane(lv,d){
 updatePlayhead.waveAt=null;
 const laneWidth=lv.clientWidth;
 lv.innerHTML='';
 const items=vItems.slice().sort((a,b)=>a.at-b.at),end=items.reduce((m,it)=>Math.max(m,itEnd(it)),0);
 let t=0;
 const mkVoid=(a,b)=>{
  const e=document.createElement('div');e.className='vvoid';e.style.left=a/d*100+'%';e.style.width=(b-a)/d*100+'%';
  e.title='Empty space ('+secs(b-a)+'): it plays as black. Double-click to close the gap (Shift + double-click also moves music, lyrics and images). Right-click for more.';
  e.innerHTML='<span>'+(b-a>=0.6?'Gap · '+secs(b-a):'')+'</span>';
  e.ondblclick=ev=>{ev.preventDefault();ev.stopPropagation();closeGap(a,b,ev.shiftKey)};
  e.oncontextmenu=ev=>{ev.preventDefault();ev.stopPropagation();openVidMenu(ev,{gap:[a,b],t:laneTime(ev)})};
  lv.appendChild(e)};
 items.forEach(it=>{if(it.at-t>0.02)mkVoid(t,it.at);t=Math.max(t,itEnd(it))});
 if(d>end+0.01){const pd=document.createElement('div');pd.className='vpad';pd.style.left=end/d*100+'%';pd.style.width=(d-end)/d*100+'%';pd.title='After the end of the video';lv.appendChild(pd)}
 vItems.slice().sort((a,b)=>videoTrack(b)-videoTrack(a)||a.at-b.at||a.uid-b.uid).forEach(it=>{
  const vs=vsOf(it.vid),bar=document.createElement('div');
  bar.className='vbar'+(it.del?' del':'')+(it.uid===selVid?' sel':'');bar.dataset.uid=it.uid;bar.dataset.track=videoTrack(it);
  bar.style.left=it.at/d*100+'%';bar.style.width=itLen(it)/d*100+'%';
  bar.style.top=(4+videoTrack(it)*(videoLaneHeight-VIDEO_BAR_HEIGHT-8)/7)+'px';
  bar.style.bottom='auto';bar.style.height=VIDEO_BAR_HEIGHT+'px';
  if(vs)bar.style.setProperty('--vc',vs.color);
  bar.innerHTML='<span class="h l"></span><span class="h r"></span>';
  if(vs?.strip&&!it.del){
   const strip=document.createElement('div');strip.className='filmstrip';strip.setAttribute('aria-hidden','true');
   strip.style.setProperty('--film-url','url("'+vs.strip+'")');
   const tiles=clamp(Math.round(itLen(it)/d*laneWidth/90),1,20);
   for(let i=0;i<tiles;i++){
    const tile=document.createElement('span'),t=it.a+itLen(it)*(i+.5)/tiles;
    const frame=clamp(Math.floor(t/Math.max(it.b,vs.dur)*12),0,11);
    tile.style.backgroundPositionX=(frame/11*100)+'%';strip.appendChild(tile);
   }
   bar.prepend(strip);
  }
  const sv=vs?waveSvg('video_'+vs.id,it.a,it.b):null;
  if(sv){bar.appendChild(sv);const active=sv.cloneNode(true);active.classList.add('played');bar.appendChild(active)}
  bar.dataset.waveStart=it.at;bar.dataset.waveEnd=itEnd(it);
  const tx=document.createElement('span');tx.className='vt';
  tx.textContent=(it.del?'Cut · ':'')+(vs?vs.name:'Video');bar.appendChild(tx);
  {const[f1,f2]=itFade(it);addFadeUI(bar,lv,it.at,itEnd(it),d,f1,f2,(k,v)=>setItFade(it,k,v),()=>{selVid=it.uid})}
  bar.title=(vs?vs.name:'video')+' ('+fmt(it.a)+' - '+fmt(it.b)+'). Drag anywhere to move freely in time and height; higher clips take priority when they overlap. Drag the ends to trim.';
  bar.onpointerdown=ev=>vDown(ev,it);
  bar.oncontextmenu=ev=>{ev.preventDefault();openVidMenu(ev,{it,t:laneTime(ev)})};
  lv.appendChild(bar)});
 lv.onpointerdown=ev=>{const c=ev.target.classList;if(ev.target===lv||c.contains('vvoid')||c.contains('vpad')||(ev.target.parentNode&&ev.target.parentNode.classList&&ev.target.parentNode.classList.contains('vvoid')))scrub(ev)};
 lv.oncontextmenu=ev=>{if(ev.target.closest&&ev.target.closest('.vbar'))return;ev.preventDefault();openVidMenu(ev,{t:laneTime(ev)})}}
function renderVideoTracks(d){
 const row=$('videoLanes').firstElementChild,lane=$('laneV');
 row.querySelector('.track-title').textContent='Video';
 row.querySelector('.tlname').title='Drag clips anywhere in this area. Higher clips take priority during overlaps, including their audio.';
 row.style.height=videoLaneHeight+'px';lane.style.height='100%';
 renderVideoLane(lane,d);
}
/* v2.0.12: editable timeline cue for cinematic bars. Its range is exported too. */
function cinemaTimes(d){
 d=Math.max(.1,Number(d)||0.1);
 const proposed=clamp(Number(S.lboxStart)||0,0,d);
 const endValue=Number(S.lboxEnd)||0;
 const limited=endValue>proposed+.3;
 const start=limited?proposed:0;
 const end=limited?clamp(endValue,start+.3,d):d;
 return {start,end,limited};
}
function refreshCineControls(){
 syncPanel();renderCinemaLane(tlExt());kickCinematicBars();
 const n=$('cinemaNote');if(n){
  const range=vdur()?cinemaTimes(vdur()):null;
  n.textContent=range?(timecode(range.start)+' → '+timecode(range.end)+' · '+(S.lboxAnim==='out'?'Exits during the last '+S.lboxOut+' seconds.':S.lboxAnim==='in'?'Enters during the first '+S.lboxIn+' seconds.':S.lboxAnim==='inout'?'Enters, holds, then exits.':'Static bars for this range.')+' Drag the purple timeline block to move or trim.'):'Import a video to choose an effect range.';
 }
}
function renderCinemaLane(d){
 const row=$('rowCinema'),lane=$('laneCinema');if(!row||!lane)return;
 lane.replaceChildren();const videoEnd=vdur();row.style.display=(d&&videoEnd&&Number(S.lbox)>0)?'flex':'none';
 if(!(d&&videoEnd&&Number(S.lbox)>0))return;
 const rg=cinemaTimes(videoEnd);
 const bar=laneBar(lane,d,'cinebar',rg.start,rg.end,'Cinematic · '+(S.lboxAnim||'static'),{
  kind:'video',items:[],read:()=>{const r=cinemaTimes(vdur());return[r.start,r.end]},
  start:()=>{pushTl()},
  move:(mode,dt)=>{
   const r=renderCinemaLane.dragBase||rg;
   if(mode==='move'){
    const st=clamp(r.start+dt,0,Math.max(0,videoEnd-(r.end-r.start)));
    S.lboxStart=+st.toFixed(3);S.lboxEnd=+(st+(r.end-r.start)).toFixed(3);
   }else if(mode==='l'){
    S.lboxStart=+clamp(r.start+dt,0,r.end-.3).toFixed(3);S.lboxEnd=+r.end.toFixed(3);
   }else{
    S.lboxStart=+r.start.toFixed(3);S.lboxEnd=+clamp(r.end+dt,r.start+.3,videoEnd).toFixed(3);
   }
   renderCinemaLane(d);kickCinematicBars();
  },
  end:(moved)=>{renderCinemaLane.dragBase=null;if(moved){syncPanel();refreshCineControls()}else {setRightTab('video');const l=$('cinemaNote');l&&l.scrollIntoView({behavior:'smooth',block:'nearest'})}}
 });
 if(bar){
  const left=document.createElement('span'),right=document.createElement('span');
  left.className='cine-time cine-time-start';right.className='cine-time cine-time-end';
  left.textContent=timecode(rg.start);right.textContent=timecode(rg.end);
  bar.append(left,right);
  const mode=S.lboxAnim||'static',length=Math.max(.3,rg.end-rg.start);
  if(mode==='in'||mode==='inout'){
   const entry=document.createElement('span');entry.className='cine-transition in';
   entry.style.width=Math.min(48,Math.min(length*.48,+S.lboxIn||1.5)/length*100)+'%';bar.appendChild(entry);
  }
  if(mode==='out'||mode==='inout'){
   const exit=document.createElement('span');exit.className='cine-transition out';
   exit.style.width=Math.min(48,Math.min(length*.48,+S.lboxOut||1.5)/length*100)+'%';bar.appendChild(exit);
  }
  bar.title='Cinematic bars '+timecode(rg.start)+' – '+timecode(rg.end)+'; shaded ends show the moving portions. Drag to move, drag end handles to trim.';
  const [h1,h2]=bar.querySelectorAll('.h');
  bar.addEventListener('pointerdown',()=>{renderCinemaLane.dragBase={start:rg.start,end:rg.end}},true);
 }
 lane.onpointerdown=e=>{if(e.target===lane)scrub(e)};
}
function renderLegend(){
 const box=$('tlLegend');if(!box)return;box.innerHTML='';
 const used=mTracks.filter(T=>cues.some(c=>c.src===T.id));
 if(mTracks.length<2&&!used.length){box.hidden=true;return}
 box.hidden=false;
 const lab=document.createElement('span');lab.textContent='Songs and the lyric lines made from them:';box.appendChild(lab);
 mTracks.forEach((T,k)=>{const c=document.createElement('span');c.className='chip';c.style.background=rgba(T.color,.35);c.style.borderColor=T.color;
  c.textContent=(k+1)+'. '+T.name.replace(/\.[^.]+$/,'');c.title='Song '+(k+1)+': '+T.name+' - its bar and its lyric lines use this color';box.appendChild(c)})}
function renderLyricLane(d){
 const ll=$('laneL');ll.replaceChildren();$('rowLy').style.display=d?'flex':'none';
 if(!d)return;
  const off=S.offset||0;let cs0,ce0,grp=null;
  /* lines that overlap in time go on their own row, so none of them hides another */
  const rowH=Math.round(clamp(trkH*0.6,34,90)),rowsEnd=[],rowOf=new Array(cues.length);
  cues.map((c,i)=>i).sort((x,y)=>cues[x].start-cues[y].start).forEach(i=>{
   const c=cues[i],st=c.start+off;let r=rowsEnd.findIndex(e=>e<=st+1e-6);
   if(r<0){r=rowsEnd.length;rowsEnd.push(0)}rowsEnd[r]=Math.max(c.end+off,st+0.25);rowOf[i]=r});
  ll.style.height=(Math.max(1,rowsEnd.length)*rowH+6)+'px';
  cues.forEach((c,i)=>{
   const b=laneBar(ll,d,'ln'+(i===activeIdx?' on':'')+(selCues.has(c)?' sel':'')+(confLevel(c.conf)&&confLevel(c.conf)!=='high'?' cf-'+confLevel(c.conf):''),c.start+off,c.end+off,c.text||'',{
    kind:'lyrics',items:()=>grp?grp.map(([q])=>q):[c],
    read:()=>[c.start+off,c.end+off],
    start:(mode,mods)=>{cs0=c.start;ce0=c.end;pushHist();
     grp=(mode==='move'&&selCues.has(c)&&selCues.size>1&&!(mods&&(mods.ctrl||mods.shift)))?[...selCues].map(q=>[q,q.start,q.end]):null},
    move:(mode,dt)=>{
     if(mode==='move'&&grp){const dd=Math.max(dt,-Math.min(...grp.map(g=>g[1])));grp.forEach(([q,a,b])=>{q.start=+(a+dd).toFixed(3);q.end=+(b+dd).toFixed(3)})}
     else if(mode==='move'){const len=ce0-cs0,ns=Math.max(0,cs0+dt);c.start=+ns.toFixed(3);c.end=+(ns+len).toFixed(3)}
     else if(mode==='l')c.start=+clamp(cs0+dt,0,ce0-0.05).toFixed(3);
     else c.end=+Math.max(cs0+0.05,ce0+dt).toFixed(3);
     cueTimeline=null;renderTimelineSoon('lyrics');renderOverlay()},
    end:(moved,mode,mods)=>{if(!moved){
      pickCue(c,mods,true);
      if(!(mods&&(mods.ctrl||mods.shift))){PV.currentTime=Math.max(0,c.start+off);if(typeof focusLine==='function')focusLine(c)}
      return}
     grp=null;renderCues()}});
   if(b){b.dataset.i=i;b.ondblclick=()=>{if(typeof focusLine==='function')focusLine(c);openQuick(c)};
    b.style.top=(3+rowOf[i]*rowH)+'px';b.style.bottom='auto';b.style.height=(rowH-4)+'px';
    b.style.lineHeight=(rowH-14)+'px';b.style.fontSize=Math.round(clamp(rowH*.35,11,17))+'px';
    const col=cueColor(c);if(col){b.style.background=rgba(col,.6);b.style.borderColor=col}}
  });
  ll.onpointerdown=ev=>{if(ev.target===ll)lineMarquee(ev,ll)};
}
var _rtq=0,timelineDirty='all';
function renderTimelineSoon(kind='all'){
 if(_rtq){if(kind!==timelineDirty)timelineDirty='all';return}
 timelineDirty=kind;
 _rtq=requestAnimationFrame(()=>{
  _rtq=0;const d=tlExt();
  if(timelineDirty==='video'&&d){
   renderVideoTracks(d);renderCinemaLane(d);renderOverviewClips(d);renderHighlights(d);lastCur=-2;updatePlayhead();syncFadeUi();
   if(PV.paused)PV.refresh();
  }else if(timelineDirty==='lyrics')renderLyricLane(d);
  else renderTimeline();
 });
}
function renderTimeline(){
 cueTimeline=null;
 if(_rtq){cancelAnimationFrame(_rtq);_rtq=0}
 const d=tlExt(),lv=$('laneV'),li=$('laneImgs'),duration=vdur(),total=playDuration();
 renderRuler();renderOverviewClips(d);renderHighlights(d);syncFadeUi();li.replaceChildren();lastCur=-2;
 const mr=$('musRows');mr.innerHTML='';updatePlayhead.waveAt=null;
 renderLegend();renderSlowLane(d);renderCinemaLane(d);renderAdjLane(d);renderTrackUi();
 if(d&&musLoaded){
  mTracks.forEach((T,k)=>{
   const row=document.createElement('div');row.className='tlrow';
   const nm=document.createElement('span');nm.className='tlname';nm.style.cursor='pointer';
   const title=document.createElement('span');title.className='track-title';
   title.textContent=T.name.replace(/\.[^.]+$/,'');nm.appendChild(title);nm.style.setProperty('--track-color',T.color);
   nm.title=T.name+' - click to work on this song. Drag the bar to move it, drag its ends to cut it, right-click it for more.';
   nm.onclick=()=>selectTrack(k);
   const lane=document.createElement('div');lane.className='lane mlane';
   row.appendChild(nm);row.appendChild(lane);mr.appendChild(row);
   const me=T.trimE===null?T.dur:T.trimE;let a0=T.delta+T.trimS,b0=T.delta+me,ts0,te0,dl0;
   const mbar=laneBar(lane,d,'mus'+(k===curMus?' sel':''),a0,b0,T.name,{
    kind:'audio',items:[T],read:()=>[T.delta+T.trimS,T.delta+(T.trimE??T.dur)],
    start:()=>{selectTrack(k,true);ts0=Math.max(T.trimS,-T.delta);te0=Math.min(T.trimE===null?T.dur:T.trimE,d-T.delta);dl0=T.delta},
    move:(mode,dt)=>{
     if(mode==='move')setDelta(dl0+dt,true,true);
     else if(mode==='l')T.trimS=clamp(ts0+dt,0,te0-0.2);
     else T.trimE=clamp(te0+dt,T.trimS+0.2,T.dur);
     renderTimelineSoon()},
    end:(moved,mode)=>{if(!moved){renderTimeline();return}if(cuesFromMusic&&cuesTrack===T.id)renderCues();renderTimeline()}});
   if(mbar){mbar.style.background=rgba(T.color,.5);mbar.style.borderColor=T.color}
   if(mbar){const[f1,f2]=trFade(T);addFadeUI(mbar,lane,a0,b0,d,f1,f2,(key,v)=>setTrFade(T,key,v),()=>selectTrack(k,true))}
   waveInBar(mbar,a0,b0,d,T);
   if(mbar){mbar.dataset.waveStart=Math.max(0,a0);mbar.dataset.waveEnd=Math.min(d,b0)}
   if(mbar){const w=mbar.querySelector('.wave');if(w)w.style.fill=rgba(T.color,.7)}
   lane.onpointerdown=ev=>{if(ev.target===lane)scrub(ev)};
   lane.oncontextmenu=ev=>{ev.preventDefault();openMusMenu(ev,k,lane,d)};
  });
 }
 renderLyricLane(d);
 $('ph').hidden=$('rulerHead').hidden=!duration;
 tlRuler().tabIndex=duration?0:-1;
 tlRuler().setAttribute('aria-valuemax',String(total));
 $('tlDuration').textContent=timecode(total);
 ['tlz','zIn','zOut','zFit'].forEach(id=>{$(id).disabled=!duration});
 if(!duration){
  updatePlayhead();
  $('tlnote').textContent='Add a video to start editing.';
  lv.innerHTML='<div class="timeline-empty"><button type="button" class="sec tiny">Add video</button><span>Start with a clip to place lyrics and audio.</span></div>';
  lv.querySelector('button').onclick=()=>$('tlAddVid').click();return;
 }
 const removed=vItems.reduce((t,c)=>t+(c.del?itLen(c):0),0);
 const count=(n,s)=>n+' '+s+(n===1?'':'s');
 $('tlnote').textContent=count(vItems.length,'clip')+' · '+count(cues.length,'lyric line')+(removed>0?' · '+timecode(duration-removed,0)+' after cuts':'')+(playDuration()<duration?' · Audio end '+timecode(playDuration()):'');
 renderVideoTracks(d);updatePlayhead();
 layers.forEach((L,i)=>{
  const row=document.createElement('div');row.className='tlrow';
  const nm=document.createElement('span');nm.className='tlname';nm.title=L.name;
  const title=document.createElement('span');title.className='track-title';title.textContent=L.name;nm.appendChild(title);
  nm.onclick=()=>{selLayer=i;setRightTab('image');renderAll()};
  const lane=document.createElement('div');lane.className='lane';
  const s=clamp(L.start,0,d),e=clamp(L.end,0,d);
  lane.onpointerdown=ev=>{if(ev.target===lane)scrub(ev)};
  row.appendChild(nm);row.appendChild(lane);li.appendChild(row);
  if(e<=s)return;
  const bar=document.createElement('div');bar.className='bar'+(i===selLayer?' sel':'');
  bar.style.left=s/d*100+'%';bar.style.width=(e-s)/d*100+'%';
  bar.innerHTML=(L.start>=0?'<span class="h l"></span>':'')+(L.end<=d?'<span class="h r"></span>':'');
  const tx=document.createElement('span');tx.className='clip-label';tx.textContent=L.name;bar.appendChild(tx);
  bar.title=L.name+'  ·  '+timecode(L.start)+'–'+timecode(L.end);
  if(L.kf){const len=Math.max(0.01,e-s),ts=new Set();Object.values(L.kf).forEach(tr=>(tr||[]).forEach(k=>ts.add(k.t)));
   ts.forEach(tt=>{if(tt<=len){const dm=document.createElement('i');dm.className='kfd';dm.style.left=tt/len*100+'%';bar.appendChild(dm)}})}
  bar.onpointerdown=ev=>dragBar(ev,i,ev.target.classList.contains('l')?'l':ev.target.classList.contains('r')?'r':'move');
  lane.appendChild(bar);
 });
 if(PV.paused)PV.refresh();
}
const PROPS=[['x','Position X %',-20,120,1],['y','Position Y %',-20,120,1],['size','Size (% of video width)',2,200,1],
 ['opacity','Opacity %',0,100,5],['rot','Rotation (deg)',-180,180,1],['blur','Blur',0,40,0.5],['glow','Glow',0,30,0.5],['fade','Fade in/out (ms)',0,2000,50]];
const PROP_KF={x:'x',y:'y',size:'scale',opacity:'opacity',rot:'rot',blur:'blur',glow:'glow'};
function renderProps(){
 const box=$('imgprops');box.innerHTML='';const L=layers[selLayer];
 if(L&&tkLocked('image')){box.innerHTML='<div class="note">The Images track is locked. Unlock it (padlock in the track bar) to edit this image.</div>';return}
 if(!L){if(layers.length)box.innerHTML='<div class="note">Click an image bar to edit it.</div>';return}
 const hd=document.createElement('div');hd.className='note';hd.style.margin='8px 0 6px';
 hd.innerHTML='Editing image: <b></b>. You can also drag it directly on the video preview.';hd.querySelector('b').textContent=L.name;box.appendChild(hd);
 const g=document.createElement('div');g.id='pgrid';
 PROPS.forEach(([k,lab,mn,mx,st])=>{
  const l=document.createElement('label');
  l.innerHTML=`<span>${lab} <output></output></span><input type="range" min="${mn}" max="${mx}" step="${st}">`;
  const inp=l.querySelector('input'),out=l.querySelector('output');inp.value=L[k]||0;out.textContent=L[k]||0;
  if(PROP_KF[k]&&KF.has(L.kf,PROP_KF[k])){inp.disabled=true;out.textContent='animated';l.title='This value is animated: edit it in the Animate tab.'}
  inp.onpointerdown=()=>pushTl();
  inp.oninput=()=>{L[k]=parseFloat(inp.value);out.textContent=L[k];renderOverlay()};
  g.appendChild(l)});
 {const l=document.createElement('label');l.innerHTML='<span>Glow colour</span><input type="color">';const ci=l.querySelector('input');ci.value=L.glowColor||'#a855f7';ci.onpointerdown=()=>pushTl();ci.oninput=()=>{L.glowColor=ci.value;renderOverlay()};g.appendChild(l)}
 [['start','Start (seconds)'],['end','End (seconds)']].forEach(([k,lab])=>{
  const l=document.createElement('label');l.innerHTML=`<span>${lab}</span><input type="number" step="0.1" min="0">`;
  const inp=l.querySelector('input');inp.value=(+L[k]).toFixed(2);
  inp.onfocus=()=>pushTl();
  inp.oninput=()=>{const x=parseFloat(inp.value);if(isNaN(x))return;L[k]=Math.max(0,x);renderTimeline();renderOverlay()};
  g.appendChild(l)});
 box.appendChild(g);
 const row=document.createElement('div');row.className='row';row.style.margin='0';
 const mk=(t,fn)=>{const b=document.createElement('button');b.className='sec';b.textContent=t;b.onclick=fn;row.appendChild(b)};
 mk('Start = playhead',()=>{if(!vdur())return;pushTl();L.start=Math.min(PV.currentTime,L.end-0.1);renderAll()});
 mk('End = playhead',()=>{if(!vdur())return;pushTl();L.end=Math.max(PV.currentTime,L.start+0.1);renderAll()});
 mk('Remove image',()=>{pushTl();layers.splice(selLayer,1);selLayer=Math.min(selLayer,layers.length-1);renderAll();renderOverlay()});
 box.appendChild(row);
}
/* ---------- Animate tab: keyframe controls ----------
   Pick what to animate (the selected image, every lyric line, or just one line), move the playhead,
   click the diamond to add a key. Between keys the value changes by itself; editing the value while a
   property has keys writes a key at the playhead. Drag a key in its strip to retime it, double-click to delete. */
const ANIM_PRESET_PAGES=[
 ['Entrances',[
  {name:'Fade in',frames:{opacity:[[0,0],[0.42,1]]}},
  {name:'Pop in',frames:{opacity:[[0,0],[0.13,1]],scale:[[0,.68],[.20,1.12],[.40,1]]}},
  {name:'Rise up',frames:{opacity:[[0,0],[.36,1]],y:[[0,12],[.48,0]]}},
  {name:'Slide from right',frames:{opacity:[[0,0],[.36,1]],x:[[0,17],[.52,0]]}},
 ]],
 ['Impact',[
  {name:'Punch zoom',frames:{scale:[[0,1],[.14,1.35],[.40,1]]}},
  {name:'Quick shake',frames:{x:[[0,0],[.08,-4],[.16,3],[.25,-1],[.38,0]]}},
  {name:'Spin reveal',frames:{opacity:[[0,0],[.36,1]],rot:[[0,-22],[.50,0]],scale:[[0,.76],[.50,1]]}},
  {name:'Glow burst',frames:{glow:[[0,0],[.16,16],[.65,0]]}},
 ]],
 ['Floating',[
  {name:'Gentle float',frames:{y:[[0,0],[.65,-3],[1.3,2],[2.0,0]]}},
  {name:'Slow drift',frames:{x:[[0,-4],[1.4,4],[2.8,0]]}},
  {name:'Soft breathe',frames:{scale:[[0,1],[1.0,1.08],[2.0,1]]}},
  {name:'Fade out',end:true,frames:{opacity:[[0,1],[.5,0]]}},
 ]],
 ['Lyric reveals',[
  {name:'Smooth letter lift',frames:{opacity:[[0,0],[.45,1]],y:[[0,6],[.6,0]]}},
  {name:'Soft scale reveal',frames:{opacity:[[0,0],[.42,1]],scale:[[0,.91],[.55,1]]}},
  {name:'Left-to-center',frames:{opacity:[[0,0],[.45,1]],x:[[0,-9],[.6,0]]}},
  {name:'Focus pull',frames:{opacity:[[0,0],[.3,1]],blur:[[0,5],[.55,0]]}},
 ]],
 ['Phrase motion',[
  {name:'Tracking settle',textOnly:true,frames:{spacing:[[0,12],[.56,0]],opacity:[[0,0],[.32,1]]}},
  {name:'Focus and lift',frames:{blur:[[0,7],[.38,0]],y:[[0,4.5],[.55,0]]}},
  {name:'Downbeat settle',frames:{scale:[[0,1.19],[.11,.97],[.3,1]],y:[[0,-3],[.24,0]]}},
  {name:'Glow afterbeat',frames:{glow:[[0,0],[.12,10],[.28,2],[.43,6],[.75,0]],scale:[[0,1],[.12,1.06],[.4,1]]}},
  {name:'Blur and rise out',end:true,frames:{opacity:[[0,1],[.52,0]],blur:[[0,0],[.52,6]],y:[[0,0],[.52,-5]]}},
  {name:'Fold away',end:true,frames:{rot:[[0,0],[.48,7]],scale:[[0,1],[.48,.82]],opacity:[[0,1],[.48,0]]}},
 ]],
 ['Beat accents',[
  {name:'Double beat',frames:{scale:[[0,1],[.09,1.16],[.2,1],[.34,1.10],[.51,1]]}},
  {name:'Quick bounce',frames:{y:[[0,0],[.12,-5],[.25,1.5],[.4,0]]}},
  {name:'Tilt hit',frames:{rot:[[0,-7],[.13,6],[.33,0]],scale:[[0,.96],[.16,1.08],[.36,1]]}},
  {name:'Glow pulse',frames:{glow:[[0,0],[.14,12],[.36,0],[.48,7],[.7,0]]}},
 ]],
 ['Ambient motion',[
  {name:'Horizontal hover',frames:{x:[[0,-2],[.8,2],[1.6,-2]]}},
  {name:'Vertical hover',frames:{y:[[0,2],[.9,-2],[1.8,2]]}},
  {name:'Gentle rotate',frames:{rot:[[0,-3],[1,3],[2,0]]}},
  {name:'Glow breathing',frames:{glow:[[0,0],[.8,7],[1.6,0]]}},
 ]],
 ['Exits',[
  {name:'Soft fade exit',end:true,frames:{opacity:[[0,1],[.65,0]]}},
  {name:'Rise and vanish',end:true,frames:{opacity:[[0,1],[.65,0]],y:[[0,0],[.65,-8]]}},
  {name:'Shrink away',end:true,frames:{opacity:[[0,1],[.55,0]],scale:[[0,1],[.55,.84]]}},
  {name:'Drift right out',end:true,frames:{opacity:[[0,1],[.75,0]],x:[[0,0],[.75,11]]}},
 ]],
];
let animPresetPage=0;
function applyAnimPreset(preset){
 const o=animOwner();if(!o)return;
 pushTl();o.obj.kf=o.obj.kf||{};
 const span=Math.max(...Object.values(preset.frames).flat().map(point=>point[0]));
 const duration=Math.min(span,o.dur*(preset.end ? .45 : .55));
 const start=preset.end?o.dur-duration:0;
 const inherited=AN.tgt==='line'?KF.textTracks(o.obj):null;
 Object.entries(preset.frames).forEach(([prop,points])=>{
  const def=KF.DEFS[o.kind][prop];if(!def)return;
  const base=+o.rest(prop)||0;
  const existing=o.obj.kf[prop]||inherited?.[prop]||[];
  const keys=points.map(([time,amount])=>{
   let value=amount;
   if(prop==='opacity'||prop==='scale')value=base*amount;
   else if(prop==='glow'||prop==='blur'||o.kind==='image')value=base+amount;
   return {t:+(start+time*duration/span).toFixed(3),v:KF.clampV(def,value),e:'inout'};
  });
  // Keep the opposite end of the track and any hand-edited keys outside this gesture.
  const first=keys[0].t,last=keys[keys.length-1].t;
  o.obj.kf[prop]=existing.filter(key=>key.t<first-.0005||key.t>last+.0005)
    .concat(keys).sort((a,b)=>a.t-b.t);
 });
 AN.sel=null;animSeek(o,start+Math.min(.03,duration/2));animChanged();
 toast('Animation preset: '+preset.name);
}
function makeAnimPresetPicker(owner){
 const wrap=document.createElement('div');wrap.className='anim-preset-picker';
 const heading=document.createElement('div');heading.className='head';heading.textContent='Animation presets';wrap.appendChild(heading);
 const nav=document.createElement('div');nav.className='preset-pager';
 const prev=document.createElement('button');prev.className='sec';prev.textContent='‹';prev.title='Previous animation page';
 const title=document.createElement('span');
 const next=document.createElement('button');next.className='sec';next.textContent='›';next.title='Next animation page';
 const content=document.createElement('div');content.className='anim-preset-grid';
 function page(){
  const [group,items]=ANIM_PRESET_PAGES[animPresetPage];title.textContent=group+'  ·  '+(animPresetPage+1)+' / '+ANIM_PRESET_PAGES.length;
  content.replaceChildren();items.filter(p=>!p.textOnly||owner.kind==='text').forEach(p=>{const b=document.createElement('button');b.className='sec';b.type='button';b.textContent=p.name;b.title=(p.end?'End of clip: ':'')+p.name+' — add editable animation keyframes';
   b.onclick=()=>applyAnimPreset(p);content.appendChild(b)})}
 prev.onclick=()=>{animPresetPage=(animPresetPage+ANIM_PRESET_PAGES.length-1)%ANIM_PRESET_PAGES.length;page()};
 next.onclick=()=>{animPresetPage=(animPresetPage+1)%ANIM_PRESET_PAGES.length;page()};
 nav.append(prev,title,next);wrap.append(nav,content);page();return wrap;
}
const AN={tgt:'image',sel:null,rows:{},key:'',last:''};
const ANIM_ORDER={image:['x','y','scale','rot','opacity','blur','glow'],text:['x','y','scale','rot','opacity','blur','glow','color','glowColor','outline','spacing']};
function animCueIdx(){
 const t=PV.currentTime||0,off=S.offset||0,i=activeCueIndex(t,off);
 return i>=0?i:nextCueIndex(t,off);
}
function animOwner(){
 if(AN.tgt==='image'){const L=layers[selLayer];if(!L)return null;
  return{obj:L,kind:'image',t0:L.start,dur:Math.max(0.1,L.end-L.start),rest:p=>KF.rest('image',p,L),id:'img'+L.uid}}
 const i=animCueIdx(),c=cues[i];if(!c)return null;
 return{obj:AN.tgt==='line'?c:S,kind:'text',t0:c.start+(S.offset||0),dur:Math.max(0.1,c.end-c.start),rest:p=>KF.rest('text',p,effStyle(c)),id:AN.tgt+i}}
const animRel=o=>(PV.currentTime||0)-o.t0;
function animAxis(o){let m=o.dur;const kf=o.obj.kf;if(kf)for(const p in kf){const tr=kf[p];if(tr&&tr.length)m=Math.max(m,tr[tr.length-1].t)}return Math.max(0.2,m)}
function animVal(o,p,t){const d=KF.DEFS[o.kind][p],tr=o.obj.kf&&o.obj.kf[p];return tr&&tr.length?KF.val(tr,Math.max(0,t),d.k):o.rest(p)}
function animSeek(o,t){PV.currentTime=clamp(o.t0+t,0,vdur()||o.t0+t)}
function animChanged(){renderAnim();renderTimeline();renderOverlay()}
function renderAnim(){
 const box=$('animpanel');if(!box||$('rtab_anim').hidden)return;
 box.innerHTML='';AN.rows={};
 if(AN.tgt==='image'&&!layers[selLayer])AN.tgt=cues.length?'all':'image';
 const top=document.createElement('div');top.className='row';top.style.margin='0 0 6px';
 const sel=document.createElement('select');sel.title='What the keyframes belong to';
 [['image',layers[selLayer]?'Image: '+layers[selLayer].name:'Image (select one on the timeline)'],['all','Lyrics: every line'],['line','Lyrics: this line only']].forEach(([v,t])=>{
  const o=document.createElement('option');o.value=v;o.textContent=t;if((v==='image'&&!layers[selLayer])||(v!=='image'&&!cues.length))o.disabled=true;sel.appendChild(o)});
 sel.value=AN.tgt;sel.onchange=()=>{AN.tgt=sel.value;AN.sel=null;renderAnim()};top.appendChild(sel);
 const o=animOwner();AN.key=o?o.id:'';
 if(!o){const n=document.createElement('div');n.className='note';n.textContent='Add an image to the timeline, or load lyrics, to start animating.';box.appendChild(top);box.appendChild(n);return}
 box.appendChild(makeAnimPresetPicker(o));
 const clr=document.createElement('button');clr.className='sec tiny';clr.textContent='Clear animation';clr.title='Remove every keyframe of this target';
 clr.disabled=!o.obj.kf;clr.onclick=()=>{pushTl();delete o.obj.kf;AN.sel=null;animChanged()};top.appendChild(clr);box.appendChild(top);
 const n=document.createElement('div');n.className='note';n.style.margin='0 0 8px';
 n.textContent=AN.tgt==='image'?'Move the playhead, then click the diamond next to a property to add a key there. Values in between change by themselves. Times are counted from the start of the image bar.'
  :AN.tgt==='all'?'These keys play on every lyric line, timed from the start of each line. A line\'s own keys (choose "this line only") replace them for that property.'
  :'These keys belong to the line under the playhead only, timed from its start.';
 box.appendChild(n);
 ANIM_ORDER[o.kind].forEach(p=>{
  const d=KF.DEFS[o.kind][p],row=document.createElement('div');row.className='kfrow';
  const add=document.createElement('button');add.className='kfadd';add.title='Add / remove a keyframe at the playhead';add.textContent='◆';
  const lab=document.createElement('span');lab.className='kfl';lab.textContent=d.l;
  const inp=document.createElement('input');inp.className='kfin';
  if(d.k==='num'){inp.type='number';inp.min=d.mn;inp.max=d.mx;inp.step=d.st}else inp.type='color';
  const pv=document.createElement('button'),nx=document.createElement('button');
  [pv,nx].forEach(b=>{b.className='sec tiny kfnav'});pv.textContent='◀';nx.textContent='▶';pv.title='Previous keyframe';nx.title='Next keyframe';
  const es=document.createElement('select');es.className='kfe';es.title='How the value travels from this key to the next';
  KF.EASES.forEach(e=>{const op=document.createElement('option');op.value=e;op.textContent=KF.ELAB[e];es.appendChild(op)});
  const strip=document.createElement('div');strip.className='kfstrip';
  row.append(add,lab,inp,pv,nx,es,strip);box.appendChild(row);
  AN.rows[p]={row,add,inp,pv,nx,es,strip,ph:null};
  const hasK=()=>KF.has(o.obj.kf,p);
  add.onclick=()=>{pushTl();const t=clamp(animRel(o),0,o.dur),tr=o.obj.kf&&o.obj.kf[p],at=KF.keyAt(tr,t,0.034);
   if(at>=0){KF.delKey(o.obj,p,at);AN.sel=null}else{const i=KF.addKey(o.obj,o.kind,p,t,o.rest(p),animVal(o,p,t));AN.sel={p,i}}
   animChanged()};
  inp.onfocus=()=>pushTl();
  inp.oninput=()=>{if(!hasK())return;const v=d.k==='num'?parseFloat(inp.value):inp.value;if(d.k==='num'&&isNaN(v))return;
   const i=KF.setKey(o.obj,p,clamp(animRel(o),0,animAxis(o)),KF.clampV(d,v));AN.sel={p,i};animStrip(p,o);renderOverlay();renderTimeline()};
  pv.onclick=()=>{const tr=o.obj.kf&&o.obj.kf[p],r=animRel(o);let k=null;(tr||[]).forEach(x=>{if(x.t<r-0.02)k=x});if(k)animSeek(o,k.t)};
  nx.onclick=()=>{const tr=o.obj.kf&&o.obj.kf[p],r=animRel(o),k=(tr||[]).find(x=>x.t>r+0.02);if(k)animSeek(o,k.t)};
  es.onchange=()=>{if(!AN.sel||AN.sel.p!==p)return;pushTl();o.obj.kf[p][AN.sel.i].e=es.value;renderOverlay()};
  strip.onpointerdown=ev=>{if(ev.target!==strip&&!ev.target.classList.contains('kfspan'))return;
   const rc=strip.getBoundingClientRect(),ax=animAxis(o);animSeek(o,clamp((ev.clientX-rc.left)/rc.width*ax,0,ax));
   listen(m=>animSeek(o,clamp((m.clientX-rc.left)/rc.width*ax,0,ax)))};
  strip.ondblclick=ev=>{if(ev.target!==strip&&!ev.target.classList.contains('kfspan'))return;
   const rc=strip.getBoundingClientRect(),ax=animAxis(o),t=clamp((ev.clientX-rc.left)/rc.width*ax,0,ax);
   pushTl();const i=KF.addKey(o.obj,o.kind,p,t,o.rest(p),animVal(o,p,t));AN.sel={p,i};animChanged()};
  animStrip(p,o);
 });
 AN.last='';animSync();
}
function animStrip(p,o){
 const R=AN.rows[p];if(!R)return;const st=R.strip,ax=animAxis(o),tr=(o.obj.kf&&o.obj.kf[p])||[];
 st.innerHTML='<i class="kfspan"></i><i class="kfph"></i>';st.firstChild.style.width=Math.min(100,o.dur/ax*100)+'%';R.ph=st.lastChild;
 tr.forEach((k,i)=>{const e=document.createElement('i');e.className='kfk'+(AN.sel&&AN.sel.p===p&&AN.sel.i===i?' on':'');
  e.style.left=k.t/ax*100+'%';e.title=k.t.toFixed(2)+' s - drag to move, double-click to delete';
  e.onpointerdown=ev=>{ev.preventDefault();ev.stopPropagation();pushTl();AN.sel={p,i};let cur=i,moved=false;const rc=st.getBoundingClientRect(),x0=ev.clientX;
   /* a plain press only selects (the element must survive, or a double-click could never reach it) */
   document.querySelectorAll('#animpanel .kfk.on').forEach(x=>x.classList.remove('on'));e.classList.add('on');
   for(const q in AN.rows)syncEase(q,o);
   listen(m=>{if(!moved&&Math.abs(m.clientX-x0)<3)return;moved=true;
    cur=KF.moveKey(o.obj,p,cur,clamp((m.clientX-rc.left)/rc.width*ax,0,ax));AN.sel={p,i:cur};animStrip(p,o);renderOverlay()},()=>{if(moved){renderAnim();renderTimeline();renderOverlay()}})};
  e.ondblclick=ev=>{ev.stopPropagation();pushTl();KF.delKey(o.obj,p,i);AN.sel=null;animChanged()};
  st.appendChild(e)});
 syncEase(p,o);
}
function syncEase(p,o){const R=AN.rows[p];if(!R)return;const on=AN.sel&&AN.sel.p===p&&o.obj.kf&&o.obj.kf[p]&&o.obj.kf[p][AN.sel.i];
 R.es.disabled=!on;if(on)R.es.value=on.e||'linear'}
/* called on every redraw: moves the playhead markers and refreshes the values (and rebuilds if the target changed) */
function animSync(){
 const pn=$('rtab_anim');if(!pn||pn.hidden)return;
 const o=animOwner();if((o?o.id:'')!==AN.key){renderAnim();return}
 if(!o)return;const rel=animRel(o),k=rel.toFixed(3)+'|'+(o.obj.kf?1:0);if(k===AN.last)return;AN.last=k;
 const ax=animAxis(o);
 for(const p in AN.rows){const R=AN.rows[p],d=KF.DEFS[o.kind][p],has=KF.has(o.obj.kf,p);
  if(R.ph)R.ph.style.left=clamp(rel/ax,0,1)*100+'%';
  R.add.classList.toggle('on',has&&KF.keyAt(o.obj.kf[p],clamp(rel,0,o.dur),0.034)>=0);
  R.inp.disabled=!has;R.row.classList.toggle('anim',has);
  if(document.activeElement!==R.inp){const v=animVal(o,p,rel);R.inp.value=d.k==='num'?(+v).toFixed(d.st<1?1:0):v}}
}
function updatePlayhead(){
 const d=tlExt(),t=d?PV.currentTime:0;
 positionPlayhead(t,d);
 const ci=d?curClip():-1,clip=vItems[ci],uid=clip?clip.uid:-1;
 const split=$('tlSplit'),cut=$('tlDel');
 const disableSplit=!clip||tkLocked('video')||t<clip.at+.05||t>itEnd(clip)-.05;
 const disableCut=!clip||tkLocked('video'),label=clip?.del?'Restore clip':'Cut clip';
 if(split.disabled!==disableSplit)split.disabled=disableSplit;
 if(cut.disabled!==disableCut)cut.disabled=disableCut;
 if(cut.textContent!==label)cut.textContent=label;
 if(uid!==lastCur){
  lastCur=uid;$('videoLanes').querySelectorAll('.vbar').forEach(e=>e.classList.toggle('cur',+e.dataset.uid===uid));
 }
 // Highlight the already-played part of both video and detached audio waveforms.
 // Keep this cheap: no SVG rebuilding, only a percentage CSS variable.
 if(d&&(updatePlayhead.waveAt==null||Math.abs(updatePlayhead.waveAt-t)>(PV.paused?0:.075))){
  updatePlayhead.waveAt=t;
  document.querySelectorAll('#laneV .vbar, #musRows .bar.mus').forEach(bar=>{
   const start=+bar.dataset.waveStart,end=+bar.dataset.waveEnd;
   if(!(end>start))return;
   const pct=Math.round(clamp((t-start)/(end-start),0,1)*1000)/10+'%';
   if(bar.style.getPropertyValue('--wave-progress')!==pct)bar.style.setProperty('--wave-progress',pct);
  });
 }
}
function skipCuts(){PV.tick()}
$('tlSplit').onclick=()=>{
 const i=curClip();if(i<0){toast('Move the playhead onto a video clip first, then split.');return}
 const c=vItems[i],t=PV.currentTime;
 if(t<c.at+0.05||t>itEnd(c)-0.05){toast('Move the playhead into the middle of a clip first, then split.');return}
 pushTl();splitAt(c,t);renderTimeline()};
$('tlDel').onclick=()=>{const i=curClip();if(i<0){toast('Move the playhead onto a video clip first.');return}pushTl();vItems[i].del=!vItems[i].del;renderTimeline()};
$('tlJoin').onclick=()=>{const i=curClip();if(i<0||i>=vItems.length-1)return;
 const a=vItems[i],b=vNb(a).next;
 if(!b){toast('There is no following clip on this video lane.');return}
 if(!adjSame(a,b)){toast('Only clips that were split apart (same video, side by side) can be joined again.');return}
 pushTl();joinClips(a,b);vItems.splice(vItems.indexOf(b),1);renderTimeline()};
$('tlGaps').onclick=()=>{
 if(!vItems.length)return;sortItems();
 const spans=vItems.map(i=>[i.at,itEnd(i)]).sort((a,b)=>a[0]-b[0]),gaps=[];let end=0;
 spans.forEach(([a,b])=>{if(a>end+0.02)gaps.push([end,a]);end=Math.max(end,b)});
 if(!gaps.length){toast('There are no gaps to close.');return}
 pushTl();vItems.forEach(i=>{let shift=0;gaps.forEach(([a,b])=>{if(i.at>=b-1e-6)shift+=b-a});i.at=+Math.max(0,i.at-shift).toFixed(3)});
 sortItems();renderAll();toast('All timeline gaps closed (video layers moved together)')};
/* Trim here: one button for both ends. Left of the middle of the song bar it cuts the start, right of it the end. */
function trackAt(t){
 const inside=k=>{const T=mTracks[k];if(!T)return false;const a=T.delta+T.trimS,b=T.delta+(T.trimE===null?T.dur:T.trimE);return t>=a&&t<=b};
 if(inside(curMus))return curMus;
 const k=mTracks.findIndex((_,i)=>inside(i));return k>=0?k:curMus;
}
function trimTrack(k,side,tv){
 const T=mTracks[k];if(!T)return;pushTl();
 const t=tv-T.delta,me=T.trimE===null?T.dur:T.trimE;
 if(side==='start')T.trimS=clamp(t,0,me-0.2);else T.trimE=clamp(t,T.trimS+0.2,T.dur);
 renderTimeline();
}
$('mTrim').onclick=()=>{
 if(!musLoaded||!vdur())return;
 const t=PV.currentTime,k=trackAt(t),T=mTracks[k];
 const a=T.delta+T.trimS,b=T.delta+(T.trimE===null?T.dur:T.trimE),side=t<(a+b)/2?'start':'end';
 if(k!==curMus)selectTrack(k);
 trimTrack(k,side,t);
 toast((mTracks.length>1?'Song '+(k+1)+' ':'The song ')+(side==='start'?'now starts here':'now ends here'));
};
$('mReset').onclick=()=>{const T=curT();if(!T)return;pushTl();T.trimS=0;T.trimE=null;renderTimeline()};
/* Right-click a song bar for the same things, at the spot you clicked. */
function closeMusMenu(){const m=$('mmenu');if(m)m.hidden=true}
function openMusMenu(ev,k,lane,d){
 const T=mTracks[k];if(!T)return;
 const rc=lane.getBoundingClientRect(),t=clamp((ev.clientX-rc.left)/rc.width*d,0,d);
 if(k!==curMus)selectTrack(k);
 const m=$('mmenu');m.innerHTML='';
 const add=(txt,fn)=>{const b=document.createElement('button');b.type='button';b.textContent=txt;b.onclick=()=>{closeMusMenu();fn()};m.appendChild(b)};
 add('Song starts here ('+fmt(t)+')',()=>trimTrack(k,'start',t));
 add('Song ends here ('+fmt(t)+')',()=>trimTrack(k,'end',t));
 add('Use the whole song again',()=>{pushTl();T.trimS=0;T.trimE=null;renderTimeline()});
 add('Fade in 1 second',()=>{pushTl();setTrFade(T,'fi',1);renderTimeline()});
 add('Fade out 1 second',()=>{pushTl();setTrFade(T,'fo',1);renderTimeline()});
 if((T.fi||0)>0||(T.fo||0)>0)add('Remove fades',()=>{pushTl();T.fi=0;T.fo=0;renderTimeline()});
 add("Auto-match to the video's sound",()=>autoAlign(k));
 add('Remove this song',()=>removeTrack(k));
 m.hidden=false;
 m.style.left=Math.max(4,Math.min(ev.clientX,window.innerWidth-m.offsetWidth-8))+'px';
 m.style.top=Math.max(4,Math.min(ev.clientY,window.innerHeight-m.offsetHeight-8))+'px';
}
document.addEventListener('pointerdown',e=>{const m=$('mmenu');if(m&&!m.hidden&&!m.contains(e.target))closeMusMenu()},true);
document.addEventListener('keydown',e=>{if(e.key==='Escape')closeMusMenu()});
window.addEventListener('blur',closeMusMenu);
$('tlscroll').addEventListener('scroll',closeMusMenu);
$('tlReset').onclick=()=>{
 if(!vItems.length)return;pushTl();
 vItems.forEach(i=>{i.del=false});
 for(let k=0;k<vItems.length-1;){const a=vItems[k],b=vItems[k+1];if(adjSame(a,b)){joinClips(a,b);vItems.splice(k+1,1)}else k++}
 renderTimeline()};
/* ----- slow-motion lane ----- */
const sortSlows=()=>slows.sort((x,y)=>x.start-y.start);
const slowTxt=k=>(Math.round(k*100)/100)+'×';
function addSlow(at){
 const d=vdur();if(!d){toast('Add a video first.');return}
 sortSlows();
 let st=clamp(at==null?(PV.currentTime||0):at,0,Math.max(0,d-0.3));
 for(const x of slows){if(st>=x.start-1e-6&&st<x.end-1e-6)st=x.end}
 let en=Math.min(d,st+3);
 const nx=slows.find(x=>x.start>=st-1e-6);if(nx)en=Math.min(en,nx.start);
 if(en-st<0.3){toast('No room for slow-mo there. Move the playhead to free space.');return}
 pushTl();
 const x={uid:++slUid,start:+st.toFixed(3),end:+en.toFixed(3),speed:parseFloat($('slSpeed').value)||0.5};
 slows.push(x);sortSlows();selSlow=x.uid;renderTimeline()}
function removeSlow(x){pushTl();slows=slows.filter(y=>y!==x);if(selSlow===x.uid)selSlow=-1;renderTimeline()}
function syncSlowUi(){
 const x=slows.find(y=>y.uid===selSlow),sel=$('slSpeed');
 if(x&&document.activeElement!==sel)sel.value=String(x.speed);
 $('slDel').disabled=!x}
function openSlowMenu(ev,x,t){
 const m=$('mmenu');m.innerHTML='';
 const add=(txt,fn)=>{const b=document.createElement('button');b.type='button';b.textContent=txt;b.onclick=()=>{closeMusMenu();fn()};m.appendChild(b)};
 if(x){selSlow=x.uid;
  [['0.75','Subtle slow motion (0.75×)'],['0.5','Half speed (0.5×)'],['0.25','Extreme slow motion (0.25×)']].forEach(([v,n])=>add(n,()=>{pushTl();x.speed=+v;renderTimeline()}));
  add('Remove this slow-mo',()=>removeSlow(x))}
 else add('Add slow-mo here',()=>addSlow(t));
 m.hidden=false;
 m.style.left=Math.max(4,Math.min(ev.clientX,window.innerWidth-m.offsetWidth-8))+'px';
 m.style.top=Math.max(4,Math.min(ev.clientY,window.innerHeight-m.offsetHeight-8))+'px'}
function renderSlowLane(d){
 const row=$('rowSlow'),ln=$('laneS');ln.innerHTML='';row.style.display=(d&&slows.length)?'flex':'none';
 if(!d||!slows.length){syncSlowUi();return}
 sortSlows();const lim=vdur();
 slows.forEach((x,i)=>{
  let s0,e0,lo,hi;
  const bar=laneBar(ln,d,'slow'+(x.uid===selSlow?' sel':''),x.start,x.end,'Slow-mo '+slowTxt(x.speed),{
   kind:'video',items:[x],read:()=>[x.start,x.end],
   start:()=>{selSlow=x.uid;pushTl();s0=x.start;e0=x.end;lo=i>0?slows[i-1].end:0;hi=i<slows.length-1?slows[i+1].start:lim},
   move:(mode,dt)=>{
    if(mode==='move'){const len=e0-s0,ns=clamp(s0+dt,lo,Math.max(lo,hi-len));x.start=+ns.toFixed(3);x.end=+(ns+len).toFixed(3)}
    else if(mode==='l')x.start=+clamp(s0+dt,lo,e0-0.3).toFixed(3);
    else x.end=+clamp(e0+dt,s0+0.3,Math.max(s0+0.3,hi)).toFixed(3);
    renderTimelineSoon()},
   end:()=>{renderAll()}});
  if(bar)bar.oncontextmenu=ev=>{ev.preventDefault();ev.stopPropagation();openSlowMenu(ev,x,laneTime(ev))}});
 ln.onpointerdown=ev=>{if(ev.target===ln)scrub(ev)};
 ln.ondblclick=ev=>{if(ev.target===ln)addSlow(laneTime(ev))};
 ln.oncontextmenu=ev=>{if(ev.target!==ln)return;ev.preventDefault();openSlowMenu(ev,null,laneTime(ev))};
 syncSlowUi()}
$('slAdd').onclick=()=>addSlow();
$('slDel').onclick=()=>{const x=slows.find(y=>y.uid===selSlow);if(!x){toast('Click a slow-mo bar first.');return}removeSlow(x)};
$('slSpeed').onchange=()=>{const x=slows.find(y=>y.uid===selSlow);if(!x)return;pushTl();x.speed=parseFloat($('slSpeed').value)||0.5;renderTimeline()};
/* The inspector can be collapsed to give the canvas more room. */
(function(){
 const st={};try{Object.assign(st,JSON.parse(localStorage.getItem('lyricsStudioPanes')||'{}'))}catch(e){}
 const apply=()=>{
  document.body.classList.remove('hideL');document.body.classList.toggle('hideR',!!st.R);
  $('showR').classList.toggle('off',!!st.R);$('showR').setAttribute('aria-expanded',st.R?'false':'true');
  $('showR').title=st.R?'Show the inspector':'Hide the inspector';
  try{localStorage.setItem('lyricsStudioPanes',JSON.stringify({R:st.R?1:0}))}catch(e){}
  setTimeout(()=>{try{fit()}catch(e){}},60)};
 $('showR').onclick=()=>{st.R=st.R?0:1;apply()};
 apply()})();
$('pscale').value=Math.round(pScale*100);
$('pscale').oninput=()=>{pScale=clamp(+$('pscale').value/100,0.4,1);try{localStorage.setItem('lyricsStudioPrev3',String(pScale))}catch(e){}fit()};
$('tlUndo').onclick=()=>histUndo();
$('tlRedo').onclick=()=>histRedo();
const numv=id=>Math.max(0,parseFloat($(id).value)||0);
$('endAtAudio').onchange=()=>{pushTl();endAtAudio=$('endAtAudio').checked;renderTimeline();flush()};
function bindFadeInput(id,kind,edge){
 const el=$(id);let editing=false;
 const update=()=>{
  const owner=kind==='video'?selItem():curT();if(!owner)return;
  if(!editing){pushTl();editing=true}
  if(kind==='video')setItFade(owner,edge,numv(id));else setTrFade(owner,edge,numv(id));
  const values=kind==='video'?itFade(owner):trFade(owner);
  el.value=String(values[edge==='fi'?0:1]);
  syncFadeUi();renderTimelineSoon(kind==='video'?'video':'all');
 };
 el.onpointerdown=()=>{editing=false};
 el.oninput=update;
 el.onchange=()=>{editing=false;renderTimeline()};
}
bindFadeInput('vfi','video','fi');bindFadeInput('vfo','video','fo');
bindFadeInput('mfi','audio','fi');bindFadeInput('mfo','audio','fo');
function syncFadeUi(){
 $('endAtAudio').checked=endAtAudio;
 const it=selItem(),T=curT(),vf=it?itFade(it):[0,0],mf=T?trFade(T):[0,0];
 const pairs=[
  ['vfi',vf[0],it?itLen(it)-vf[1]:0,!!it],['vfo',vf[1],it?itLen(it)-vf[0]:0,!!it],
  ['mfi',mf[0],T?trLen(T)-mf[1]:0,!!T],['mfo',mf[1],T?trLen(T)-mf[0]:0,!!T]];
 pairs.forEach(([id,v,limit,enabled])=>{
  const e=$(id);if(!e)return;
  e.disabled=!enabled;e.max=String(Math.max(0.1,limit));
  if(document.activeElement!==e)e.value=String(v||0);
  const out=$(id+'Out'),shown=document.activeElement===e?(+e.value||0):(v||0);
  if(out&&document.activeElement!==out)out.textContent=shown.toFixed(1);
 });
}

/* images */
function uploadImage(f,uid){
 const p=fetch('/image',{method:'POST',body:f,headers:{'X-Filename':encodeURIComponent(f.name)}})
  .then(r=>r.json()).then(j=>{if(j.error)throw new Error(j.error);srv[uid]=j.id});
 upl[uid]=p;p.catch(()=>{});
}
$('imgAdd').onclick=()=>$('imgFile').click();
$('imgFile').onchange=()=>{
 const files=[...$('imgFile').files];$('imgFile').value='';
 const d=vdur();
 if(!d){$('tlnote').textContent='Choose a video in the Media tab first, then add images.';return}
 if(!files.length)return;
 pushTl();
 files.forEach(f=>{
  const uid=++uidN,t=Math.min(PV.currentTime||0,Math.max(0,d-0.5));
  layers.push({uid,name:f.name,url:URL.createObjectURL(f),start:t,end:Math.min(d,t+5),x:50,y:50,size:30,opacity:100,rot:0,fade:0});
  uploadImage(f,uid);selLayer=layers.length-1;setRightTab('image')});
 renderAll();renderOverlay();
};
function renderImages(t){
 const box=$('imgs'),v=PV,live=new Set(),IV=tkVis('image'),sc=(STG.h||box.clientHeight||1080)/1080;
 layers.forEach((L,i)=>{
  live.add(L.uid);let el=imgEls[L.uid];
  if(!el){el=document.createElement('img');el.src=L.url;el.draggable=false;el.onpointerdown=e=>dragImage(e,L.uid);imgEls[L.uid]=el;box.appendChild(el)}
  const on=IV&&t>=L.start&&t<L.end;let a=0;
  if(on){a=1;if(L.fade>0){const f=L.fade/1000;a=clamp(Math.min((t-L.start)/f,(L.end-t)/f),0,1)}}
  else if(IV&&i===selLayer&&v.paused)a=0.3;
  if(a===0){setCss(el,'display:none');return}
  const kv=L.kf?KF.evalTracks(L.kf,Math.max(0,t-L.start),'image'):{},g=(p,d)=>kv[p]!==undefined?kv[p]:d;
  const bl=g('blur',L.blur||0),gl=g('glow',L.glow||0);let fl='';
  if(bl>0)fl+=`blur(${(bl*sc).toFixed(2)}px) `;
  if(gl>0){const sh=`drop-shadow(0 0 ${(1.2*gl*sc).toFixed(2)}px ${rgba(L.glowColor||'#a855f7',Math.min(1,gl/1.5))}) `;fl+=sh+sh}   /* two chained stages, like the export */
  setCss(el,`left:${g('x',L.x)}%;top:${g('y',L.y)}%;width:${g('scale',L.size)}%;transform:translate(-50%,-50%) rotate(${g('rot',L.rot)}deg);opacity:${a*g('opacity',L.opacity)/100};`+(fl?`filter:${fl};`:'')+`display:${a>0?'block':'none'};`+(i===selLayer&&v.paused?'outline:2px dashed #a855f7;':''));
 });
 Object.keys(imgEls).forEach(k=>{if(!live.has(+k)){imgEls[k].remove();delete imgEls[k]}});
}
function dragImage(e,uid){
 const i=layers.findIndex(L=>L.uid===uid);if(i<0)return;
 e.preventDefault();e.stopPropagation();selLayer=i;pushTl();
 setRightTab('image');const L=layers[i],st=flatMeasure(()=>$('stage').getBoundingClientRect()),x0=L.x,y0=L.y,px=e.clientX,py=e.clientY;
 const rel=()=>Math.max(0,(PV.currentTime||0)-L.start),kx=KF.has(L.kf,'x'),ky=KF.has(L.kf,'y'),xs=kx?KF.evalTracks(L.kf,rel(),'image').x:x0,ys=ky?KF.evalTracks(L.kf,rel(),'image').y:y0;
 listen(ev=>{const nx=Math.round((xs+(ev.clientX-px)/st.width*100)*10)/10,ny=Math.round((ys+(ev.clientY-py)/st.height*100)*10)/10;
  if(kx)KF.setKey(L,'x',rel(),nx);else L.x=nx;if(ky)KF.setKey(L,'y',rel(),ny);else L.y=ny;renderOverlay()},renderAll);
 renderAll();
}

/* ---------- music file: lyrics source, auto-match, preview and export audio ---------- */
/* Every song you add is one entry in mTracks. musDelta / musTrimS / ... always mean the song that is selected right now. */
const mTracks=[];let curMus=0,vidCount=1;
const curT=()=>mTracks[curMus]||null;
function defMus(name,get,set){Object.defineProperty(window,name,{configurable:true,get,set:set||(()=>{})})}
defMus('musLoaded',()=>mTracks.length>0);
defMus('musDur',()=>curT()?curT().dur:0,v=>{if(curT())curT().dur=v});
defMus('musTrimS',()=>curT()?curT().trimS:0,v=>{if(curT())curT().trimS=v});
defMus('musTrimE',()=>curT()?curT().trimE:null,v=>{if(curT())curT().trimE=v});
defMus('musDelta',()=>curT()?curT().delta:0,v=>{if(curT())curT().delta=v});
defMus('musName',()=>curT()?curT().name:'');
let cuesFromMusic=false,cuesTrack=null,lastMute=null,lastGC='';
/* The undo history should not treat "a song was added / removed" as a step of its own. */
function absorbHist(){try{if(typeof flush==='function'&&typeof H!=='undefined'){flush();H.last=H.pend=getState();syncUndoUi()}}catch(e){}}
function syncMusUi(){
 const T=curT();$('musbox').hidden=!T;
 const sel=$('mtrack');sel.innerHTML='';
 mTracks.forEach((t,k)=>{const o=document.createElement('option');o.value=k;o.textContent=(k+1)+'. '+t.name;sel.appendChild(o)});
 if(T){sel.value=curMus;$('mdelta').value=T.delta;$('mvol').value=T.vol;$('mvo').textContent=T.vol}
 $('mLyrics').hidden=!T;$('mlimitbox').hidden=!T;$('mRemove').hidden=!T;$('mtrack').parentElement.hidden=mTracks.length<2;
}
async function useTrack(i){
 const T=mTracks[i===undefined?curMus:i];if(!T)return;
 try{await fetch('/music-use',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({id:T.id})})}catch(e){}
}
function selectTrack(i,quiet){
 if(i<0||i>=mTracks.length||i===curMus)return;
 curMus=i;syncMusUi();useTrack(i);if(!quiet)renderTimeline();
}
function setDelta(v,shift,quiet,T=curT()){
 if(!T)return;
 v=Math.round((+v||0)*1000)/1000;const d=Math.round((v-T.delta)*1000)/1000;
 const move=shift&&cuesFromMusic&&cuesTrack===T.id&&d!==0;
 if(move)cueTimeline=null;
 if(move)cues.forEach(c=>{c.start=+(c.start+d).toFixed(3);c.end=+(c.end+d).toFixed(3)});
 T.delta=v;if(T===curT())$('mdelta').value=v;
 if(!quiet){if(move)renderCues();else renderTimeline()}
}
function songsEnd(except){
 const o=mTracks.filter(t=>t!==except).map(t=>t.delta+(t.trimE===null?t.dur:t.trimE));
 return o.length?Math.max(...o):0;
}
async function setMusic(f,makeLyrics,opts){
 const m=$('mnote');$('musbox').hidden=false;m.className='note';
 m.textContent='Reading the music file...';
 const id=(opts&&opts.id)||('m'+Date.now().toString(36)+Math.random().toString(36).slice(2,6));
 try{
  const r=await fetch('/music',{method:'POST',body:f,headers:{'X-Filename':encodeURIComponent(f.name),'X-Track':id}});
  const j=await r.json();if(j.error)throw new Error(j.error);
  if(!j.has_audio||j.silent){
   try{await fetch('/music-drop',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({id:j.id||id})})}catch(e){}
   throw new Error('No usable sound found in that file.')}
  const T={id:j.id||id,name:f.name,color:TCOL[tcN++%TCOL.length],dur:+j.duration||0,delta:0,trimS:0,trimE:null,vol:100,fi:0,fo:0,url:URL.createObjectURL(f),audio:new Audio()};
  if(opts&&opts.pre)Object.assign(T,opts.pre);
  T.audio.preload='auto';T.audio.src=T.url;T.audio.addEventListener('play',initAudio);hookAudio(T.audio);
  const wp=document.createElementNS('http://www.w3.org/2000/svg','path');wp.id='wp_music_'+T.id;wp.setAttribute('d','');$('wdefs').appendChild(wp);
  const prevEnd=songsEnd(null);
  mTracks.push(T);curMus=mTracks.length-1;loadWave('music_'+T.id);
  if(!$('lySearchTitle').value.trim())$('lySearchTitle').value=f.name.replace(/\.[^.]+$/,'').replace(/[_]+/g,' ').trim();
  $('status').className='note';$('status').textContent='Music loaded: '+f.name+'. Press "Make lyrics from the music file" to get the lyrics.';
  syncMusUi();absorbHist();lastMute=null;
  if(mTracks.length>1&&!probed&&prevEnd>0)T.delta=Math.round(prevEnd*1000)/1000;   /* no video sound to match against yet: put it after the others */
  setDelta(T.delta,false);
  m.textContent='Music: '+f.name+' ('+fmt(j.duration)+').';renderTimeline();
 }catch(e){
  m.className='note err';m.textContent='Error: '+e.message;
  if(!mTracks.length)$('musbox').hidden=true;
  if(makeLyrics){$('status').className='err';$('status').textContent='Error: '+e.message}
  return}
 if(!(opts&&opts.noAlign))await autoAlign(curMus,true);
 if(makeLyrics)await doTranscribe(null,f.name,'music',$('status'));
}
async function detachAudio(it){
 const st=$('status');st.className='note';st.textContent='Splitting the audio from the video...';
 try{
  const r=await fetch('/audio-from-video',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({id:it.vid})});
  if(!r.ok){let j={};try{j=await r.json()}catch(e){}throw new Error(j.error||'Could not split the audio.')}
  const blob=await r.blob(),vs=vsOf(it.vid),base=((vs&&vs.name)||'video').replace(/\.[^.]+$/,'');
  const f=new File([blob],base+' (audio).mp3',{type:'audio/mpeg'});
  pushTl();
  await setMusic(f,false,{noAlign:true,pre:{delta:Math.round((it.at-it.a)*1000)/1000,trimS:it.a,trimE:it.b}});
  it.mute=true;
  if($('mmode').value!=='mix')$('mmode').value='mix';
  renderTimeline();
  st.className='note';st.textContent='Audio split off into its own song track. The clip is muted; move or trim the audio track independently.';
 }catch(e){st.className='err';st.textContent='Error: '+e.message}
}
async function autoAlign(i,isNew,forced){
 if(typeof i!=='number')i=curMus;
 const T=mTracks[i],m=$('mnote');if(!T)return;
 const position=JSON.stringify([T.delta,T.trimS,T.trimE]),job=Symbol();T._alignJob=job;
 if(i!==curMus){curMus=i;syncMusUi()}
 m.className='note';
 const after=()=>{const e=songsEnd(T);if(isNew&&mTracks.length>1&&e>0){setDelta(Math.round(e*1000)/1000,false,false,T);return true}return false};
 if(!probed){m.textContent='Music: '+T.name+'. Choose a video and I will match the music to its sound.';return}
 m.textContent="Matching the music to the video's sound...";
 try{
  await useTrack(i);
  const cand=[forced,selItem(),...vItems].filter(x=>x&&vsOf(x.vid)&&vsOf(x.vid).probed);
  const it=cand[0]||null,voff=it?it.at-it.a:0;
  const r=await fetch('/align',{method:'POST',headers:{'X-Vid':it?it.vid:'','X-Track':T.id}});const j=await r.json();if(j.error)throw new Error(j.error);
  if(!mTracks.includes(T)||T._alignJob!==job||timelineDragging||position!==JSON.stringify([T.delta,T.trimS,T.trimE]))return;
  if(j.reason){if(after()){m.textContent='The video has no sound to match against, so this song was put after the other one. Drag it or use the offset box to move it.';return}
   m.textContent="The video has no sound to match against, so the music starts at the video's start. Use the offset box to move it.";return}
  if(j.ok){setDelta(j.delta+voff,true,false,T);m.textContent='Matched: the song begins at '+(j.delta+voff).toFixed(2)+'s of the timeline (confidence '+j.score+'). Lyrics made from the music follow it.'}
  else if(after())m.textContent='No clear match found (confidence '+j.score+'), so this song was put right after the other one. Drag it or use the offset box to move it.';
  else m.textContent="No clear match found (confidence "+j.score+"), so the music starts at the video's start. Use the offset box: it is the video time where the song's first second plays (negative if the video starts partway into the song).";
 }catch(e){m.className='note err';m.textContent='Could not match: '+e.message}
}
async function autoAlignAll(forced){
 const keep=curMus;
 for(let i=0;i<mTracks.length;i++)await autoAlign(i,false,forced);
 if(mTracks.length&&keep<mTracks.length&&keep!==curMus){curMus=keep;syncMusUi();useTrack(keep);renderTimeline()}
}
async function removeTrack(k){
 const T=mTracks[k];if(!T)return;
 unhookAudio(T.audio);try{T.audio.pause();T.audio.removeAttribute('src');T.audio.load()}catch(e){}
 URL.revokeObjectURL(T.url);mTracks.splice(k,1);delete WAVE['music_'+T.id];
 const wp=$('wp_music_'+T.id);if(wp)wp.remove();
 if(cuesTrack===T.id){cuesFromMusic=false;cuesTrack=null}
 if(k<curMus)curMus--;else if(k===curMus)curMus=Math.min(k,mTracks.length-1);
 if(curMus<0)curMus=0;
 try{fetch('/music-drop',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({id:T.id})})}catch(e){}
 if(mTracks.length)useTrack(curMus);else{$('mnote').textContent='';$('mLyrics').hidden=true}
 syncMusUi();lastMute=null;absorbHist();renderTimeline();toast('Song removed');
}
function trackFadeAt(T,tv){const[a,b]=trFade(T),s0=T.delta+T.trimS,e0=s0+trLen(T);let f=1;
 if(a>0)f=Math.min(f,(tv-s0)/a);if(b>0)f=Math.min(f,(e0-tv)/b);return clamp(f,0,1)}
let _fadeA=-1;
function updateFade(){
 const t=PV.currentTime||0,it=topVideoAt(t);let f=1;
 if(it&&!it.del){const[a,b]=itFade(it);if(a>0)f=Math.min(f,(t-it.at)/a);if(b>0)f=Math.min(f,(itEnd(it)-t)/b);f=clamp(f,0,1)}
 const o=Math.round((1-f)*100)/100;
 if(o!==_fadeA){_fadeA=o;$('fadeov').style.opacity=o}
 const el=PV.el;if(el&&it){const vol=(it.mute||tkMuted('video'))?0:clamp(pVol*f,0,1);if(Math.abs(el.volume-vol)>0.005)el.volume=vol}}
function musicSync(){
 const v=PV,mode=$('mmode').value,on=musLoaded&&mode!=='off'&&vidLoaded;
 const mute=on&&mode==='replace';
 if(mute!==lastMute){v.muted=mute;lastMute=mute}
 mTracks.forEach(T=>{
  const a=T.audio;
  if(!on||!tkVis('audio')||tkMuted('audio')){if(!a.paused)a.pause();return}
  const nextVol=clamp(T.vol/100,0,1)*pVol*trackFadeAt(T,v.currentTime);
  if(Math.abs(a.volume-nextVol)>.006)a.volume=nextVol;
  const target=v.currentTime-T.delta;
  if(target<T.trimS||(a.duration&&target>=a.duration)||(T.trimE!==null&&target>=T.trimE)){if(!a.paused)a.pause();return}
  if(v.paused){if(!a.paused)a.pause();if(Math.abs(a.currentTime-target)>0.05)a.currentTime=target;return}
  const nowm=performance.now();
  if(Math.abs(a.currentTime-target)>0.12&&!a.seeking&&nowm-(T._sk||0)>400){a.currentTime=target;T._sk=nowm}
  if(a.paused&&nowm-(T._pk||0)>250){T._pk=nowm;a.play().catch(()=>{})}
 });
}
$('musBtn').onclick=()=>$('musFile').click();
$('mAdd').onclick=()=>$('musFile').click();
$('musFile').onchange=async()=>{const fs=[...$('musFile').files];$('musFile').value='';for(const f of fs)await setMusic(f,false)};
$('mvol').oninput=()=>{const T=curT();if(T)T.vol=+$('mvol').value;$('mvo').textContent=$('mvol').value};
/* Preview volume: one master level for the video sound and the added music (preview only). */
let pVol=1;try{const x=parseFloat(localStorage.getItem('lyricsStudioVol'));if(x>=0&&x<=1)pVol=x}catch(e){}
$('pvol').value=Math.round(pVol*100);PV.volume=pVol;
$('pvol').oninput=()=>{pVol=clamp(+$('pvol').value/100,0,1);PV.volume=pVol;mTracks.forEach(T=>{T.audio.volume=clamp(T.vol/100,0,1)*pVol});
 try{localStorage.setItem('lyricsStudioVol',String(pVol))}catch(e){}};
$('mmode').addEventListener('change',()=>renderTimeline());
$('mvol').onchange=()=>renderTimeline();
$('mdelta').onchange=()=>setDelta($('mdelta').value,true);
$('mAlign').onclick=()=>autoAlign();
$('mtrack').onchange=()=>selectTrack(+$('mtrack').value);
$('mRemove').onclick=()=>removeTrack(curMus);
$('mLyrics').onclick=async()=>{await useTrack();doTranscribe(null,musName,'music',$('status'))};

/* ---------- more videos: each one becomes its own clip ---------- */
async function addVideos(files,from){
 let t=from;
 for(const f of files){const it=await addVideo(f,t);t=it?itEnd(it):t}}
$('vidAddBtn').onclick=()=>{if(!vidLoaded){$('vidFile').click();return}addAt=null;$('vidAddFile').click()};
$('tlSplitAud')&&($('tlSplitAud').onclick=()=>{const it=selItem()||vItems.find(i=>PV.currentTime>=i.at&&PV.currentTime<itEnd(i));if(it&&!it.del)detachAudio(it);else{$('status').className='err';$('status').textContent='Select a video clip on the timeline first.'}});
$('tlAddVid').onclick=()=>{if(!vidLoaded){$('vidFile').click();return}addAt=null;$('vidAddFile').click()};
$('vidAddFile').onchange=async()=>{const fs=[...$('vidAddFile').files],at=addAt;addAt=null;$('vidAddFile').value='';
 if(!vidLoaded){await addVideo(fs[0],0,true);fs.shift()}
 await addVideos(fs,at)};

/* ---------- per-line style editor (step 4, the "Aa" button) ---------- */
let openCue=null,previewStop=null;
const SPEEDS=[['Fast',{animSpan:25,animFade:120}],['Normal',{animSpan:60,animFade:250}],['Slow',{animSpan:100,animFade:550}]];
const LSPEC=[
 ['font','Font','select',FONTS],['size','Size (% of height)','range',[2,30,0.5]],
 ['color','Text color','color'],['outlineColor','Outline color','color'],['outline','Outline width','range',[0,8,0.5]],
 ['glowColor','Glow color (needs Glow on)','color'],
 ['bold','Bold','check'],['italic','Italic','check'],['upper','UPPERCASE','check'],
 ['vpos','Vertical','select',[['bottom','Bottom'],['middle','Middle'],['top','Top']]],
 ['hpos','Horizontal','select',[['left','Left'],['center','Center'],['right','Right']]],
 ['margin','Edge margin %','range',[0,20,1]],['fade','Fade in/out (ms)','range',[0,1000,50]],
 ['anim','Animate each','select',[['none','Whole line (off)'],['letter','Letter by letter'],['word','Word by word']]],
 ['animSpan','Reveal time % of the line (lower = faster)','range',[10,100,5]],
 ['animFade','Fade per letter/word ms (lower = faster)','range',[50,1000,25]],
 ['animOut','Fade out the same way','check']
];
function buildLineStyle(c,row){
 const box=document.createElement('div');box.className='cstyle';
 const t=document.createElement('div');t.className='ct';
 t.textContent='This line only. Anything you leave alone follows the main style (or this line’s look).';box.appendChild(t);
 const grid=document.createElement('div');grid.className='cgrid';box.appendChild(grid);
 const mark=()=>{const sb=row&&row.querySelector('.sty');if(sb)sb.classList.toggle('mod',!!(c.o&&Object.keys(c.o).length))};
 const set=(k,v)=>{(c.o=c.o||{})[k]=v;mark();renderOverlay()};
 const cur=effStyle(c);
 LSPEC.forEach(([k,lab,type,opt])=>{
  const l=document.createElement('label');
  if(type==='check'){l.className='chk';l.innerHTML=`<input type="checkbox"> ${lab}`;
   const i=l.querySelector('input');i.checked=!!cur[k];i.onchange=()=>set(k,i.checked)}
  else{
   l.innerHTML=`<span>${lab}${type==='range'?' <output></output>':''}</span>`;let el;
   if(type==='select'){el=document.createElement('select');
    el.innerHTML=opt.map(o=>Array.isArray(o)?`<option value="${o[0]}">${o[1]}</option>`:`<option style="font-family:'${o}'">${o}</option>`).join('');
    el.value=cur[k];el.onchange=()=>set(k,el.value)}
   else if(type==='color'){el=document.createElement('input');el.type='color';el.value=cur[k];el.oninput=()=>set(k,el.value)}
   else{el=document.createElement('input');el.type='range';el.min=opt[0];el.max=opt[1];el.step=opt[2];el.value=cur[k];
    const o=l.querySelector('output');o.textContent=cur[k];
    el.oninput=()=>{const v=parseFloat(el.value)||0;o.textContent=v;set(k,v)}}
   l.appendChild(el)}
  grid.appendChild(l)});
 const r2=document.createElement('div');r2.className='crow';
 const mk=(txt,fn,title)=>{const b=document.createElement('button');b.className='sec tiny';b.textContent=txt;if(title)b.title=title;b.onclick=fn;r2.appendChild(b)};
 const sp=document.createElement('span');sp.className='note';sp.style.margin='0';sp.textContent='Animation speed:';r2.appendChild(sp);
 SPEEDS.forEach(([n,v])=>mk(n,()=>{pushHist();c.o=Object.assign(c.o||{},v);if(effStyle(c).anim==='none')c.o.anim='letter';renderCues()},
  'Sets how fast the letters appear (turns on letter-by-letter if the line has no animation yet)'));
 mk('Preview line',()=>playLine(c),'Play the video around this line');
 mk('Apply to all lines',()=>{pushHist();cues.forEach(q=>{q.o=Object.assign({},q.o||{},c.o||{})});renderCues()},'Copy this line’s custom settings to every line');
 mk('Reset this line',()=>{pushHist();delete c.o;renderCues()},'Back to the main style');
 box.appendChild(r2);
 let armed=true;
 box.addEventListener('focusin',()=>{if(armed){pushHist();syncUndoUi();armed=false}});
 box.addEventListener('focusout',()=>{armed=true});
 return box;
}
function playLine(c){const v=PV;if(!vidLoaded)return;const off=S.offset||0;
 v.currentTime=Math.max(0,c.start+off-0.5);previewStop=c.end+off+0.4;v.play().catch(()=>{})}
function stopPreview(){const v=PV;
 if(previewStop!==null&&(v.paused||v.currentTime>=previewStop)){if(!v.paused)v.pause();previewStop=null}}
/* Snap to audio: move each line's start to the real onset in the sound */
$('snapBtn').onclick=async()=>{
 const n=$('cnote');if(!cues.length)return;
 const src=(cuesFromMusic&&musLoaded)?'music':(probed?'video':'');
 if(!src){n.textContent='Choose a video with sound (or a music file) first, so there is audio to snap to.';return}
 n.className='note busy';n.textContent='Snapping lines to the audio...';
 try{
  const order=cues.map((_,i)=>i).sort((a,b)=>cues[a].start-cues[b].start);
  /* group the lines by the song they came from (one group when there is only one song or the video's own sound) */
  const groups=new Map();
  if(src==='music'){
   const one=mTracks.find(t=>t.id===cuesTrack);
   order.forEach(i=>{
    let k;
    if(one)k=mTracks.indexOf(one);
    else{const c=cues[i],mid=(c.start+c.end)/2;let best=1e18;k=0;
     mTracks.forEach((T,j)=>{const a=T.delta+T.trimS,b=T.delta+(T.trimE===null?T.dur:T.trimE),dist=mid<a?a-mid:mid>b?mid-b:0;if(dist<best){best=dist;k=j}})}
    if(!groups.has(k))groups.set(k,[]);groups.get(k).push(i)});
  }else groups.set(-1,order);
  let moved=0,tot=0;const shifts=[];
  pushHist();
  for(const [k,idx] of groups){
   const T=k>=0?mTracks[k]:null,d=T?T.delta:0;if(T)await useTrack(k);
   const r=await fetch('/refine',{method:'POST',headers:{'Content-Type':'application/json'},
    body:JSON.stringify({source:src,cues:idx.map(i=>({start:cues[i].start-d,end:cues[i].end-d}))})});
   const j=await r.json();if(j.error)throw new Error(j.error);
   idx.forEach((i,q)=>{cues[i].start=+(j.cues[q].start+d).toFixed(3);cues[i].end=+(j.cues[q].end+d).toFixed(3)});
   moved+=j.moved;tot+=idx.length;shifts.push(j.avg*idx.length);
  }
  renderCues();
  const avg=tot?shifts.reduce((x,y)=>x+y,0)/tot:0;
  $('cnote').textContent=`Snapped ${moved} of ${cues.length} lines to the audio (average shift ${Math.round(avg*1000)} ms). Undo brings the old times back.`;
 }catch(e){n.className='note err';n.textContent='Could not snap: '+e.message;return}
 $('cnote').className='note';
};

/* ---------- quick line editor: click the lyrics on the video to restyle that line right there ---------- */
let qCue=null;
function focusLine(c){
 const v=PV;if(!vidLoaded||!c)return;
 const off=S.offset||0,t=v.currentTime;
 v.pause();
 if(!(t>=c.start+off&&t<c.end+off))v.currentTime=Math.max(0,c.start+off+0.05);
}
function closeQuick(){qCue=null;const q=$('qedit');q.hidden=true;q.innerHTML=''}
function openQuick(c){
 qCue=c;const q=$('qedit');q.hidden=false;q.innerHTML='';
 const i=cues.indexOf(c);
 const hd=document.createElement('div');hd.className='qh';
 const t=document.createElement('span');t.className='t';t.textContent='Editing line '+(i+1)+' of '+cues.length;hd.appendChild(t);
 const mk=(txt,fn,title)=>{const b=document.createElement('button');b.className='sec tiny';b.innerHTML=txt;b.title=title||'';b.onclick=fn;hd.appendChild(b)};
 const go=d=>{const k=cues.indexOf(qCue)+d;if(k<0||k>=cues.length)return;focusLine(cues[k]);openQuick(cues[k])};
 mk('&#9664;',()=>go(-1),'Previous line');
 mk('&#9654;',()=>go(1),'Next line');
 mk('In list',()=>{setLeftTab('lyrics');openCue=c;renderCues();const r=$('cue'+cues.indexOf(c));if(r)r.scrollIntoView({block:'center',behavior:'smooth'})},'Show this line in the Lyrics tab (to change its timing)');
 mk('Done',closeQuick,'Close');
 q.appendChild(hd);
 const ta=document.createElement('textarea');ta.rows=2;ta.value=c.text;
 ta.addEventListener('focus',()=>{pushHist();syncUndoUi()});
 ta.oninput=()=>{c.text=ta.value;syncCueText(c,ta);renderOverlay()};
 ta.onchange=()=>{const r=$('cue'+cues.indexOf(c)+' textarea');if(r)r.value=c.text};
 q.appendChild(ta);
 q.appendChild(buildLineStyle(c,null));
}
$('line').addEventListener('click',e=>{
 e.stopPropagation();
 if(dragMoved){dragMoved=false;return}
 const c=SHOWN;if(!c||!cues.includes(c))return;
 focusLine(c);openQuick(c);renderOverlay();
});
$('line').addEventListener('dblclick',e=>e.stopPropagation());
/* Drag the lyrics anywhere on the video. The spot is stored as % of the frame, goes into the export
   (\pos) and is remembered. Looks / lines that have their own spot keep it separately. */
let dragMoved=false;
(()=>{
 const ln=$('line');let d=null;
 const target=()=>{const v=PV,c=SHOWN;
  if(curLook>=0&&LOOKS[curLook]&&(v.paused||!vidLoaded))return LOOKS[curLook];
  if(c&&c.o&&hasPos(c.o))return c.o;
  if(c&&c.v>0&&LOOKS[c.v-1])return LOOKS[c.v-1];
  return S};
 ln.addEventListener('pointerdown',e=>{
  if(e.button!==0||fsEl())return;
  let r,sr;flatMeasure(()=>{r=ln.getBoundingClientRect();sr=$('stage').getBoundingClientRect()});
  const ax={left:0,center:.5,right:1}[ANCH.hpos]||0,ay={top:0,middle:.5,bottom:1}[ANCH.vpos]||0;
  d={x:e.clientX,y:e.clientY,ax:r.left+r.width*ax-sr.left,ay:r.top+r.height*ay-sr.top,W:sr.width,H:sr.height,on:false,id:e.pointerId,t:target()};
 });
 ln.addEventListener('pointermove',e=>{
  if(!d)return;const dx=e.clientX-d.x,dy=e.clientY-d.y;
  if(!d.on){if(Math.hypot(dx,dy)<5)return;d.on=true;dragMoved=true;try{ln.setPointerCapture(d.id)}catch(_){}ln.classList.add('drag')}
  let px=Math.max(0,Math.min(100,(d.ax+dx)/d.W*100)),py=Math.max(0,Math.min(100,(d.ay+dy)/d.H*100));
  /* gentle snap to the middle lines and the edges */
  [50].forEach(m=>{if(Math.abs(px-m)<1.5)px=m;if(Math.abs(py-m)<1.5)py=m});
  d.t.posX=Math.round(px*10)/10;d.t.posY=Math.round(py*10)/10;
  lcKey='';lcLinesKey='';renderOverlay();
 });
 const end=()=>{if(!d)return;const was=d.on;d=null;ln.classList.remove('drag');if(was){savePos();setTimeout(()=>{dragMoved=false},0)}};
 ln.addEventListener('pointerup',end);ln.addEventListener('pointercancel',end);
 $('posReset').onclick=()=>{
  S.posX=null;S.posY=null;LOOKS.forEach(L=>{delete L.posX;delete L.posY});cues.forEach(c=>{if(c.o){delete c.o.posX;delete c.o.posY}});
  savePos();lcKey='';lcLinesKey='';renderOverlay()};
})();
document.addEventListener('keydown',e=>{if(e.key==='Escape'&&!$('qedit').hidden&&!fsEl())closeQuick()});
$('posHide').textContent='Close';$('posHide').title='Close this note';
$('posHide').onclick=()=>$('posnote').classList.remove('open');
$('posInfo').onclick=()=>$('posnote').classList.toggle('open');
function paintRange(el){el.style.setProperty('--p',((el.value-el.min)/(el.max-el.min)*100)+'%')}
['pvol','pscale'].forEach(id=>{const el=$(id);paintRange(el);el.addEventListener('input',()=>paintRange(el))});
/* tells the app this window is still open (lets the desktop version quit when you close it) */
/* Idle timeout: tell the app when you last did something. If nothing happens for a long time the app
   warns here and then quits by itself (a running export or transcription never counts as idle). */
let lastInput=Date.now(),beatFails=0,idleEnd=0,stopped=false;
const quietSecs=()=>{const v=PV;return(v&&!v.paused&&!v.ended)?0:Math.round((Date.now()-lastInput)/1000)};
function showStopped(msg){
 stopped=true;const b=$('idlebar');b.className='stopped';b.hidden=false;
 b.textContent=msg||'Sl-Envy has stopped (it was closed or timed out from inactivity). Start app.py again, then reload this page. Your edits in this page are still here until you reload.';
}
function showIdle(left){
 if(stopped){stopped=false}
 const b=$('idlebar');
 if(left==null||left>(window.IDLE_WARN||60)){idleEnd=0;b.hidden=true;return}
 idleEnd=Date.now()+left*1000;b.className='';b.hidden=false;tickIdle();
}
function tickIdle(){
 if(!idleEnd||stopped)return;
 const s=Math.max(0,Math.ceil((idleEnd-Date.now())/1000));
 $('idlebar').textContent='No activity - Sl-Envy will close in '+s+' s to free your PC. Click or press any key to keep it running.';
}
setInterval(tickIdle,1000);
const beat=()=>fetch('/alive?idle='+quietSecs()).then(r=>r.json()).then(j=>{beatFails=0;window.IDLE_WARN=j.warn||60;showIdle(j.left)}).catch(()=>{if(++beatFails>=2)showStopped()});
beat();setInterval(beat,5000);
['pointerdown','pointermove','keydown','wheel','touchstart'].forEach(ev=>addEventListener(ev,()=>{
 lastInput=Date.now();if(idleEnd&&!stopped){idleEnd=0;$('idlebar').hidden=true;beat()}},{capture:true,passive:true}));
/* borderless window (only when opened by the EXE with pywebview): custom minimize / maximize / close */
const wapi=()=>window.pywebview&&window.pywebview.api;
async function initWindowChrome(){
 const a=wapi();if(!a)return;
 let custom=false;
 try{custom=!!(await a.is_frameless())}catch(e){}
 document.body.classList.toggle('frameless',custom);
 // The drag region is needed only in optional legacy frameless mode. In the
 // default native frame, Windows itself handles all title-bar dragging/snapping.
 document.querySelector('#topbar').classList.toggle('pywebview-drag-region',custom);
 document.querySelector('#topbar .spacer').classList.toggle('pywebview-drag-region',custom);
}
window.addEventListener('pywebviewready',initWindowChrome);initWindowChrome();
$('wcMin').onclick=()=>{const a=wapi();if(a)a.minimize()};
function toggleMax(){const a=wapi();if(!a)return;try{const r=a.toggle_max();if(r&&r.then)r.then(m=>document.body.classList.toggle('wmax',!!m))}catch(e){}}
$('wcMax').onclick=toggleMax;
/* drag the window edges / corners to resize (borderless window has no native resize border) */
document.querySelectorAll('.rz').forEach(h=>{
 let st=null,busy=false,pend=null;
 const send=()=>{if(busy||!pend)return;const p=pend;pend=null;busy=true;
  Promise.resolve(wapi().resize_to(p[0],p[1])).catch(()=>{}).then(()=>{busy=false;send()})};
 h.addEventListener('pointerdown',async e=>{
  if(e.button!==0||!wapi())return;e.preventDefault();
  try{h.setPointerCapture(e.pointerId)}catch(_){}
  st={x:e.screenX,y:e.screenY};
  const ok=await wapi().begin_resize(h.dataset.e);if(!ok)st=null});
 h.addEventListener('pointermove',e=>{if(!st)return;pend=[e.screenX-st.x,e.screenY-st.y];send()});
 const end=()=>{st=null;pend=null};
 h.addEventListener('pointerup',end);h.addEventListener('pointercancel',end);
});
$('wcClose').onclick=()=>{const a=wapi();if(a)a.close_app()};
// Native Windows title bar handles double-click maximize and snap automatically.
async function doUpdate(url,body,ask){
 if(!confirm(ask+' Sl-Envy restarts, so export or save anything you need first.'))return;
 let r,j;try{r=await fetch(url,{method:'POST',headers:{'X-Update':'1'},body:body});j=await r.json()}catch(err){alert('Update failed: '+err);return}
 if(!r.ok){alert(j.error||'Update failed');return}
 showStopped('Done ('+(j.version||'?')+'). Sl-Envy is restarting in a new window - you can close this one.');
 try{window.close()}catch(e){}
}
$('updBtn').onclick=()=>$('updFile').click();
$('updFile').onchange=e=>{const f=e.target.files[0];e.target.value='';if(f)doUpdate('/update',f,'Install '+f.name+'? Your current version is kept, so you can undo it.')};
$('updBack').onclick=()=>doUpdate('/update-rollback',null,'Go back to the version before the last update?');
$('quitBtn').onclick=async()=>{
 if(!confirm('Quit Sl-Envy? The app stops running (your exported videos are already saved).'))return;
 try{await fetch('/quit',{method:'POST',headers:{'X-Quit':'1'}})}catch(e){}
 showStopped('Sl-Envy has been closed. You can close this window.');
 try{window.close()}catch(e){}
};

/* ---------- library: clips Medal saved on this PC, one click to put them on the timeline ---------- */
const LIBST={loaded:false,items:[],busy:false};
const libDur=s=>{s=Math.max(0,s||0);return Math.floor(s/60)+':'+String(Math.floor(s%60)).padStart(2,'0')};
const libAgo=t=>{const d=(Date.now()/1000-t)/86400;return d<1?'today':d<2?'yesterday':d<30?Math.floor(d)+' days ago':new Date(t*1000).toLocaleDateString()};
async function libLoad(rescan,quiet){
 const note=$('libNote');if(!quiet){note.className='note busy';note.textContent='Looking for clips...'}
 let j;try{j=await(await fetch('/lib-list'+(rescan?'?rescan=1':''))).json()}catch(e){note.className='note err';note.textContent='Could not read the library.';return}
 LIBST.loaded=true;LIBST.items=j.items||[];LIBST.trash=!!j.trash;$('libFolder').value=j.folder||'';libFillGames();clearTimeout(libPoll.t);if(j.pending>0)libPoll.t=setTimeout(()=>{if(!$('libDrawer').hidden)libLoad(false,true)},3000);
 note.className='note';
 note.textContent=j.folder&&!LIBST.items.length?('No video files found in '+j.folder+'. Medal may save your clips somewhere else: paste that folder above (Medal: Settings > Clips > Clip location) and press Use.'):j.folder?(LIBST.items.length+' clip'+(LIBST.items.length===1?'':'s')+' found. Hover to preview, click or drag one onto the timeline.'):'Medal folder not found. Paste the folder where Medal saves clips (in Medal: Settings > Clips > Clip location), then press Use.';
 libRender(quiet === true)}
const LIBF={game:'',len:''};
const libPoll={t:0};
const libObs=('IntersectionObserver' in window)?new IntersectionObserver(es=>es.forEach(e=>{
 if(!e.isIntersecting)return;const c=e.target;libObs.unobserve(c);
 c.querySelector('.th').style.backgroundImage='url(/lib-thumb?id='+c.dataset.id+')'}),{rootMargin:'200px'}):null;
function libFillGames(){
 const sel=$('libGame'),cur=sel.value,cnt={};
 LIBST.items.forEach(i=>{cnt[i.game]=(cnt[i.game]||0)+1});
 const names=Object.keys(cnt).sort((a,b)=>cnt[b]-cnt[a]||a.localeCompare(b));
 sel.innerHTML='';const o0=document.createElement('option');o0.value='';o0.textContent='All games ('+LIBST.items.length+')';sel.appendChild(o0);
 names.forEach(n=>{const o=document.createElement('option');o.value=n;o.textContent=n+' ('+cnt[n]+')';sel.appendChild(o)});
 sel.value=cnt[cur]?cur:''}
const libLenOk=(d,k)=>!k||(d==null?false:k==='s'?d<30:k==='m'?d>=30&&d<60:k==='l'?d>=60&&d<=121:d>121);
function libRender(quiet=false){
 const q=$('libSearch').value.trim().toLowerCase(),sort=$('libSort').value,gm=$('libGame').value,ln=$('libLen').value;
 let a=LIBST.items.filter(i=>(!q||(i.name+' '+i.sub+' '+i.game).toLowerCase().includes(q))&&(!gm||i.game===gm)&&libLenOk(i.dur,ln));
 a.sort(sort==='old'?(x,y)=>x.mtime-y.mtime:sort==='name'?(x,y)=>x.name.localeCompare(y.name):sort==='big'?(x,y)=>y.size-x.size:(x,y)=>y.mtime-x.mtime);
 const g=$('libGrid'),visible=a.slice(0,300),cards=g.querySelectorAll('.libcard');
 if(quiet && cards.length && cards.length===visible.length && visible.every((item,n)=>cards[n].dataset.id===item.id)){
  visible.forEach((item,n)=>{cards[n].querySelector('.du').textContent=item.dur!=null?libDur(item.dur):''});
  return;
 }
 libHover.off();if(libObs)libObs.disconnect();g.textContent='';
 a.slice(0,300).forEach(i=>{
  const b=document.createElement('button');b.className='libcard';b.dataset.id=i.id;b.title=i.name+'.'+i.ext+' (drag it onto the timeline, or click to add)';b.draggable=true;
  b.innerHTML='<div class="th"><button class="rm" title="Delete this clip">&#10005;</button><span class="gm"></span><span class="du"></span></div><div class="nm"></div><div class="sb"></div>';
  b.querySelector('.nm').textContent=i.name;b.querySelector('.gm').textContent=i.game;
  b.querySelector('.du').textContent=i.dur!=null?libDur(i.dur):'';
  b.querySelector('.sb').textContent=libAgo(i.mtime)+' · '+(i.size/1048576).toFixed(0)+' MB';
  b.onclick=()=>libAdd(i,b);
  b.querySelector('.rm').onclick=ev=>{ev.stopPropagation();libDelete(i)};
  b.ondragstart=ev=>{ev.dataTransfer.setData('text/x-libclip',i.id);ev.dataTransfer.setData('text/plain',i.name);ev.dataTransfer.effectAllowed='copy';libHover.off(b)};
  b.onmouseenter=()=>libHover.on(b,i);b.onmouseleave=()=>libHover.off(b);
  g.appendChild(b);
  if(libObs)libObs.observe(b);else b.querySelector('.th').style.backgroundImage='url(/lib-thumb?id='+i.id+')'});
 if(a.length>300){const n=document.createElement('div');n.className='note';n.style.gridColumn='1/-1';n.textContent='Showing the first 300 of '+a.length+'. Use search or the filters to narrow down.';g.appendChild(n)}
 if(!a.length&&LIBST.items.length){const n=document.createElement('div');n.className='note';n.style.gridColumn='1/-1';n.textContent='No clips match these filters.';g.appendChild(n)}}
const libHover={
 pv:null,card:null,timer:null,
 on(card,item){
  if(card===this.card)return;
  this.off();this.card=card;
  this.timer=setTimeout(()=>{
   if(this.card!==card || !card.isConnected)return;
   const pv=document.createElement('video');
   this.pv=pv;pv.muted=true;pv.loop=true;pv.autoplay=true;pv.playsInline=true;
   pv.style.cssText='position:absolute;inset:0;width:100%;height:100%;object-fit:cover;pointer-events:none;opacity:0';
   pv.onplaying=()=>{if(pv.videoWidth)pv.style.opacity='1'};
   pv.onerror=()=>{if(this.pv===pv){pv.style.opacity='0';card.title='Could not decode this clip preview. Click to add the original clip.'}};
   const th=card.querySelector('.th');th.prepend(pv);
   pv.src='/lib-clip?preview=1&id='+encodeURIComponent(item.id);
   pv.play().catch(()=>{});
  },180);
 },
 off(card){
  if(card && card!==this.card)return;
  clearTimeout(this.timer);this.card=null;
  const pv=this.pv;this.pv=null;
  if(pv){pv.onplaying=null;pv.onerror=null;pv.pause();pv.removeAttribute('src');pv.load();pv.remove()}
 }
};
async function libAdd(i,card,from){
 if(LIBST.busy)return;LIBST.busy=true;card&&card.classList.add('busy');
 const note=$('vnote');note.className='note busy';note.textContent='Loading "'+i.name+'" from your library...';
 try{
  const r=await fetch('/lib-clip?id='+i.id);if(!r.ok)throw new Error('The clip could not be read.');
  const f=new File([await r.blob()],i.name+'.'+i.ext,{type:'video/mp4'});
  if(!vidLoaded){resetVideos();vidFile=f;vidCount=1;renderAll();refreshExport();await addVideo(f,0,true)}
  else await addVideo(f,from==null?null:from)
 }catch(e){note.className='note err';note.textContent=e.message||'Could not add the clip.'}
 finally{LIBST.busy=false;card&&card.classList.remove('busy')}}
async function libDelete(i){
 const how=LIBST.trash?'It will go to your recycle bin.':'This deletes the file from your PC for good.';
 if(!confirm('Delete "'+i.name+'.'+i.ext+'"?\n'+how))return;
 try{const r=await fetch('/lib-delete',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({id:i.id})});
  const j=await r.json();if(!r.ok)throw new Error(j.error||'Could not delete it.');
  LIBST.items=LIBST.items.filter(x=>x.id!==i.id);libFillGames();libRender();toast('Deleted '+i.name)}
 catch(e){$('libNote').className='note err';$('libNote').textContent=e.message}}
/* drag a clip from the panel onto the timeline (or the preview) to drop it there */
{const tls=$('tlscroll');
 const over=ev=>{if(ev.dataTransfer&&[...ev.dataTransfer.types].includes('text/x-libclip')){ev.preventDefault();ev.dataTransfer.dropEffect='copy';tls.classList.add('libdrop')}};
 const drop=async ev=>{
  if(!ev.dataTransfer||![...ev.dataTransfer.types].includes('text/x-libclip'))return;
  ev.preventDefault();tls.classList.remove('libdrop');
  const it=LIBST.items.find(x=>x.id===ev.dataTransfer.getData('text/x-libclip'));if(!it)return;
  let from=null;
  if(vidLoaded&&ev.currentTarget===tls){const left=tls.getBoundingClientRect().left+tlRuler().offsetLeft;if(ev.clientX>=left)from=laneTime(ev)}
  await libAdd(it,null,from)};
 tls.addEventListener('dragover',over);tls.addEventListener('dragleave',ev=>{if(!tls.contains(ev.relatedTarget))tls.classList.remove('libdrop')});tls.addEventListener('drop',drop);
 const st=$('stagewrap');if(st){st.addEventListener('dragover',over);st.addEventListener('drop',drop)}
 document.addEventListener('dragend',()=>tls.classList.remove('libdrop'))}
/* Open / close the Medal drawer. It lives in <body> (not inside the left panel), so it still works when the left panel is closed. */
document.body.appendChild($('libDrawer'));
function libToggle(open){
 const d=$('libDrawer');if(open===undefined)open=d.hidden;
 if(!open)libHover.off();
 d.hidden=!open;$('libHandle').classList.toggle('on',open);
 if(open&&!LIBST.loaded)libLoad(false)}
$('libHandle').onclick=e=>{e.stopPropagation();libToggle()};
$('libMin').onclick=()=>libToggle(false);
document.addEventListener('keydown',e=>{if(e.key==='Escape'&&!$('libDrawer').hidden&&$('kbmodal').hidden&&!fsEl())libToggle(false)});
$('libRefresh').onclick=()=>libLoad(true);
$('libSearch').oninput=libRender;$('libSort').onchange=libRender;$('libGame').onchange=libRender;$('libLen').onchange=libRender;
$('libClear').onclick=()=>{$('libSearch').value='';$('libGame').value='';$('libLen').value='';libRender()};
$('libSet').onclick=async()=>{
 const note=$('libNote');
 try{const r=await fetch('/lib-folder',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({folder:$('libFolder').value})});
  const j=await r.json();if(!r.ok)throw new Error(j.error||'Could not use that folder.');await libLoad(true)}
 catch(e){note.className='note err';note.textContent=e.message}};
$('libFolder').onkeydown=e=>{if(e.key==='Enter')$('libSet').click()};
/* ---------- editor chrome: one workflow rail and one contextual inspector ---------- */
/* v2.0.12: compact settings navigator; keeps every original feature in its tab. */
function featureSections(tab){
 const root=$('rtab_'+tab);if(!root)return [];
 return [...root.querySelectorAll('.sect,.psec')].filter(el=>el.querySelector(':scope > h3,:scope > .head') && (!el.closest('.pgroup') || !el.closest('.pgroup').hidden));
}
function initFeatureGroups(){
 for(const group of document.querySelectorAll('#paneR .psec,#paneR .sect')){
  if(group.dataset.navReady)continue;
  const heading=group.querySelector(':scope > h3,:scope > .head');if(!heading)continue;
  group.dataset.navReady='1';
  const toggle=document.createElement('button');toggle.type='button';toggle.className='feature-group-toggle';toggle.title='Expand or collapse this group';toggle.textContent='−';toggle.setAttribute('aria-expanded','true');
  toggle.onclick=()=>{const closed=group.classList.toggle('feature-collapsed');toggle.textContent=closed?'+':'−';toggle.setAttribute('aria-expanded',String(!closed))};
  heading.appendChild(toggle);
  // Put important editing controls first; rarely used effects remain one click away.
  if(group.closest('#rtab_video')){
   const name=(heading.firstChild?.textContent||'').trim();
   if(name!=='Cinematic bars'&&name!=='Motion blur trails'){
    group.classList.add('feature-collapsed');toggle.textContent='+';toggle.setAttribute('aria-expanded','false');
   }
  }
 }
}
function refreshFeatureJump(){
 initFeatureGroups();
 const tab=workspaceCur,nav=$('featureJumpBar'),sel=$('featureJump');
 if(!nav||!sel)return;
 const list=featureSections(tab);
 nav.hidden=!list.length;
 sel.replaceChildren();
 list.forEach((group,i)=>{
  if(!group.id)group.id='fxGroup_'+tab+'_'+i;
  const label=group.querySelector(':scope > h3,:scope > .head')?.childNodes[0]?.textContent?.trim()||'Settings';
  const opt=document.createElement('option');opt.value=group.id;opt.textContent=label;sel.appendChild(opt);
 });
}
(function(){
 const sel=$('featureJump'),expand=$('featureExpand');if(!sel)return;
 sel.onchange=()=>{
  const group=$(sel.value);if(!group)return;
  if(group.classList.contains('feature-collapsed'))group.querySelector('.feature-group-toggle')?.click();
  group.scrollIntoView({behavior:'smooth',block:'start'});
  group.classList.remove('feature-attention');void group.offsetWidth;group.classList.add('feature-attention');
 };
 expand.onclick=()=>featureSections(workspaceCur).forEach(g=>{if(g.classList.contains('feature-collapsed'))g.querySelector('.feature-group-toggle')?.click()});
})();

const WORKSPACES={
 media:['CREATE · STEP 1','Media','Bring in your video and music, then create timed lyrics.'],
 lyrics:['CREATE · STEP 2','Lyrics','Edit the words, fine-tune timing, and review every line.'],
 style:['DESIGN','Style','Choose a preset or craft the exact look of your lyrics.'],
 video:['DESIGN','Video FX','Shape the color, texture, framing, and motion of your video.'],
 image:['DESIGN','Overlays','Position and customize images on your canvas.'],
 anim:['DESIGN','Animate','Add keyframes and bring text or images to life.'],
 export:['FINISH · STEP 3','Export','Choose your destination, review quality, and render your video.']
};
let workspaceCur='media',styleCurTab='Text';
function activateWorkspace(t){
 if(!WORKSPACES[t])return;
 workspaceCur=t;document.body.dataset.workspace=t;
 document.querySelectorAll('#ltabs button[data-t]').forEach(b=>{const on=b.dataset.t===t;b.classList.toggle('on',on);if(on)b.setAttribute('aria-current','page');else b.removeAttribute('aria-current')});
 document.querySelectorAll('#rtabs button[data-t]').forEach(b=>b.classList.toggle('on',b.dataset.t===t));
 ['media','lyrics'].forEach(n=>{$('tab_'+n).hidden=n!==t});
 ['style','video','image','anim','export'].forEach(n=>{$('rtab_'+n).hidden=n!==t});
 const info=WORKSPACES[t];$('inspectorEyebrow').textContent=info[0];$('inspectorTitle').textContent=info[1];$('inspectorDesc').textContent=info[2];
 if(t==='anim')renderAnim();
 if(t==='style')showTab(styleCurTab||'Text');
 if(t==='video')showTab('Video FX');
 refreshFeatureJump();
 // Each inspector tab has its own scroll context. Start at the top when
 // switching tabs so Overlays never opens at the previous tab's scroll offset.
 const active=$('rtab_'+t);
 if(active && active.scrollTop) active.scrollTop=0;
}
function revealWorkspace(t){if(document.body.classList.contains('hideR'))$('showR').click();activateWorkspace(t)}
function setLeftTab(t){revealWorkspace(t)}
function setRightTab(t){revealWorkspace(t)}
(function(){
 document.querySelectorAll('#ltabs button[data-t]').forEach(b=>b.onclick=()=>revealWorkspace(b.dataset.t));
 document.querySelectorAll('#rtabs button[data-t]').forEach(b=>b.onclick=()=>revealWorkspace(b.dataset.t));
 $('goExport').onclick=()=>revealWorkspace('export');
 activateWorkspace(workspaceCur);
 $('emptyBtn').onclick=()=>$('vidFile').click();
 $('empty').addEventListener('click',()=> $('vidFile').click());
 $('empty').addEventListener('keydown',event=>{
  if(event.key==='Enter'||event.key===' '){event.preventDefault();$('vidFile').click()}
 });
$('emptyMedal').onclick=e=>{e.stopPropagation();libToggle(true)};
 $('kbHelp').onclick=()=>{$('kbmodal').hidden=false};
 $('kbClose').onclick=()=>{$('kbmodal').hidden=true};
 $('kbmodal').addEventListener('pointerdown',e=>{if(e.target===$('kbmodal'))$('kbmodal').hidden=true});
 /* draggable splitters (remembered between visits) */
 const root=document.documentElement.style;
 function grip(el,prop,axis,min,max,sign){
  try{const s=parseInt(localStorage.getItem('ls_'+prop));if(s>=min&&s<=max)root.setProperty(prop,s+'px')}catch(e){}
  el.addEventListener('pointerdown',e=>{
   e.preventDefault();const st=axis==='x'?e.clientX:e.clientY;
   const cur=parseInt(getComputedStyle(document.documentElement).getPropertyValue(prop))||min;
   el.classList.add('drag');
   const mv=ev=>{const d=((axis==='x'?ev.clientX:ev.clientY)-st)*sign;root.setProperty(prop,Math.max(min,Math.min(max,cur+d))+'px')};
   const up=()=>{window.removeEventListener('pointermove',mv);window.removeEventListener('pointerup',up);el.classList.remove('drag');
    try{localStorage.setItem('ls_'+prop,String(parseInt(root.getPropertyValue(prop))))}catch(e){}};
   window.addEventListener('pointermove',mv);window.addEventListener('pointerup',up);
  });
 }
 grip($('gripL'),'--lw','x',240,560,1);
 grip($('gripR'),'--rw','x',260,600,-1);
 grip($('gripT'),'--th','y',150,Math.max(300,Math.round(window.innerHeight*0.7)),-1);
 if('ResizeObserver' in window)new ResizeObserver(()=>{fit();if(curTab)showTab(curTab)}).observe($('stagewrap'));
 window.addEventListener('resize',()=>setTimeout(fit,0));
 /* keyboard shortcuts (ignored while typing in a field) */
 document.addEventListener('keydown',e=>{
  if(e.key==='Escape'&&!$('kbmodal').hidden){$('kbmodal').hidden=true;return}
  const tg=e.target,tag=(tg.tagName||'').toLowerCase();
  if(tag==='input'||tag==='textarea'||tag==='select'||e.ctrlKey||e.metaKey||e.altKey)return;
  const v=PV;
  const seek=d=>{if(!vidLoaded)return;e.preventDefault();v.currentTime=Math.max(0,Math.min(v.duration||0,v.currentTime+d))};
  if(e.code==='Space'){if(tag==='button'||tag==='summary')return;e.preventDefault();$('play').click()}
  else if(e.key==='ArrowLeft')seek(e.shiftKey?-1:-0.1);
  else if(e.key==='ArrowRight')seek(e.shiftKey?1:0.1);
  else if(e.key==='Home'){if(vidLoaded){e.preventDefault();v.currentTime=0}}
  else if(e.key==='End'){if(vidLoaded){e.preventDefault();v.currentTime=v.duration||0}}
  else if(e.key==='s'||e.key==='S')$('tlSplit').click();
  else if(e.key==='Delete'&&selCues.size){e.preventDefault();$('selDel').click()}
  else if(e.key==='d'||e.key==='D'||e.key==='Delete')$('tlDel').click();
  else if(e.key==='='||e.key==='+')setZoom(tlZoom*1.4);
  else if(e.key==='-')setZoom(tlZoom/1.4);
  else if(e.key==='0')setZoom(1);
  else if(e.key==='?')$('kbmodal').hidden=!$('kbmodal').hidden;
 });
})();
/* Timeline viewport and ruler. Every lane shares this width and time origin. */
let tlZoom=1,trkH=64,majorStep=1,followPlayhead=true,snapEnabled=false;
let rulerWidth=-1,rulerDuration=-1,overviewClipState='';
const WAVE={video:null};
const tlRuler=()=>$('laneR');
const tlBounds=()=>tlRuler().getBoundingClientRect();
function timecode(t,places=2){
 const unit=10**places,n=Math.max(0,Math.round(t*unit));
 const mins=String(Math.floor(n/(60*unit))).padStart(2,'0');
 const secs=String(Math.floor(n/unit)%60).padStart(2,'0');
 return mins+':'+secs+(places?'.'+String(n%unit).padStart(places,'0'):'');
}
function renderRuler(){
 const d=tlExt(),w=tlRuler().clientWidth,tl=$('tl');
 if(d===rulerDuration&&w===rulerWidth)return;
 rulerDuration=d;rulerWidth=w;
 const ticks=$('rulerTicks');ticks.replaceChildren();
 tl.style.removeProperty('--major-grid');tl.style.removeProperty('--minor-grid');
 if(!d||!w){updateOverview();return}
 const goal=84*d/w,pow=10**Math.floor(Math.log10(goal));
 majorStep=Math.max(0.05,([1,2,5,10].find(n=>n*pow>=goal)||10)*pow);
 const subdivisions=majorStep/pow===2?4:5;
 tl.style.setProperty('--major-grid',majorStep/d*100+'%');
 tl.style.setProperty('--minor-grid',majorStep/subdivisions/d*100+'%');
 const frag=document.createDocumentFragment();
 const places=majorStep<0.1?2:majorStep<1?1:0;
 for(let i=0;i*majorStep<d;i++){
  const t=i*majorStep,tick=document.createElement('span');
  tick.className='tick';tick.style.left=t/d*100+'%';tick.textContent=timecode(t,places);frag.appendChild(tick);
 }
 ticks.appendChild(frag);updateOverview();
}
function renderOverviewClips(d){
 const state=JSON.stringify([d,vItems.map(it=>[it.uid,it.at,itLen(it),it.del,vsOf(it.vid)?.color])]);
 if(state===overviewClipState)return;
 overviewClipState=state;
 const frag=document.createDocumentFragment();
 if(d)for(const it of vItems){
  const clip=document.createElement('span');clip.classList.toggle('del',!!it.del);
  clip.style.left=it.at/d*100+'%';clip.style.width=itLen(it)/d*100+'%';
  const color=vsOf(it.vid)?.color;if(color)clip.style.setProperty('--vc',color);
  frag.appendChild(clip);
 }
 $('overviewClips').replaceChildren(frag);
}
function updateOverview(){
 const sc=$('tlscroll'),lane=tlRuler(),el=$('tlOverview'),max=Math.max(0,sc.scrollWidth-sc.clientWidth);
 const w=lane.clientWidth||1,d=tlExt(),start=clamp(sc.scrollLeft/w,0,1),width=clamp(1-max/w,0,1);
 el.style.setProperty('--view-start',start*100+'%');el.style.setProperty('--view-width',width*100+'%');
 const enabled=!!(d&&max);el.tabIndex=enabled?0:-1;
 el.setAttribute('aria-disabled',String(!enabled));
 el.setAttribute('aria-valuenow',String(max?Math.round(sc.scrollLeft/max*100):0));
 el.setAttribute('aria-valuetext','Visible from '+timecode(start*d)+' to '+timecode(Math.min(1,start+width)*d));
}
function setZoom(z,cx){
 z=clamp(z,1,60);if(!tlExt()||Math.abs(z-tlZoom)<1e-6)return;
 const sc=$('tlscroll'),r=tlBounds(),sr=sc.getBoundingClientRect();
 const left=sr.left+tlRuler().offsetLeft,right=sr.left+sc.clientWidth;
 if(right<=left||!r.width)return;
 const playhead=r.left+r.width*PV.currentTime/tlExt();
 const x=clamp(cx??(playhead>=left&&playhead<right?playhead:(left+right)/2),left,right);
 const fraction=clamp((x-r.left)/r.width,0,1);
 tlZoom=z;sc.style.setProperty('--tlz',z);
 const next=tlBounds();sc.scrollLeft+=next.left+fraction*next.width-x;
 $('tlz').value=Math.round(Math.log(z)/Math.log(60)*100);
 $('tlz').setAttribute('aria-valuetext',z.toFixed(1)+' times');
 renderRuler();updateOverview();renderTimelineSoon('video');
}
function tlFollow(){
 if(!followPlayhead||timelineDragging||tlZoom<=1||PV.paused||performance.now()<overviewHold)return;
 const n=performance.now();if(n-(tlFollow.t||0)<90)return;tlFollow.t=n;
 const sc=$('tlscroll'),r=tlBounds(),left=sc.getBoundingClientRect().left+tlRuler().offsetLeft;
 const w=sc.clientWidth-tlRuler().offsetLeft,d=tlExt();if(!d||w<=0)return;
 const x=r.left+r.width*PV.currentTime/d;
 if(x>left+w-24||x<left)sc.scrollLeft+=x-left-w*.22;
}
let overviewHold=0;
(function(){
 const sc=$('tlscroll'),nav=$('tlOverview');
 const pauseFollow=()=>{overviewHold=performance.now()+1800};
 const panTo=x=>{pauseFollow();sc.scrollLeft=x};
 nav.onpointerdown=e=>{
  if(e.button!==0||nav.getAttribute('aria-disabled')==='true')return;
  nav.focus({preventScroll:true});
  const r=nav.getBoundingClientRect(),left=r.left+nav.clientLeft,width=nav.clientWidth;
  const lane=tlRuler().clientWidth,view=sc.clientWidth-tlRuler().offsetLeft;
  const at=ev=>(ev.clientX-left)/width*lane;
  const grab=at(e)-sc.scrollLeft,offset=grab>=0&&grab<=view?grab:view/2;
  const move=ev=>panTo(at(ev)-offset);
  move(e);timelinePointer(e,move,null,false);
 };
 nav.onkeydown=e=>{
  const step=Math.max(16,(sc.clientWidth-tlRuler().offsetLeft)*.18);
  const dest={ArrowLeft:sc.scrollLeft-step,ArrowRight:sc.scrollLeft+step,Home:0,End:sc.scrollWidth}[e.key];
  if(dest===undefined)return;e.preventDefault();e.stopPropagation();panTo(dest);
 };
 sc.addEventListener('scroll',updateOverview,{passive:true});
 sc.addEventListener('wheel',e=>{
  const dy=e.deltaY*(e.deltaMode===1?33:1);
  if((e.ctrlKey||e.metaKey)&&tlExt()){e.preventDefault();pauseFollow();setZoom(tlZoom*Math.exp(-dy*.0025),e.clientX)}
  else if(e.altKey){
   e.preventDefault();trkH=clamp(trkH*Math.exp(-dy*.002),48,150);
   $('paneT').style.setProperty('--trk',Math.round(trkH)+'px');renderTimelineSoon();
  }else if(e.shiftKey&&tlZoom>1&&dy){e.preventDefault();panTo(sc.scrollLeft+dy)}
  else if(e.deltaX)pauseFollow();
 },{passive:false});
 $('tlz').oninput=()=>{pauseFollow();setZoom(60**($('tlz').value/100))};
 $('zIn').onclick=()=>setZoom(tlZoom*1.5);
 $('zOut').onclick=()=>setZoom(tlZoom/1.5);
 $('zFit').onclick=()=>setZoom(1);
 const videoSpace=$('videoSpace'),videoSpaceValue=$('videoSpaceValue');
 videoSpace.value=String(videoLaneHeight);videoSpaceValue.textContent=videoLaneHeight+' px';
 videoSpace.oninput=()=>{
  videoLaneHeight=clamp(+videoSpace.value,112,280);videoSpaceValue.textContent=videoLaneHeight+' px';
  try{localStorage.setItem('lyricsStudioVideoSpace',String(videoLaneHeight))}catch(e){}
  renderVideoTracks(tlExt());
 };
 $('tlSnap').onclick=()=>{snapEnabled=!snapEnabled;$('tlSnap').setAttribute('aria-pressed',String(snapEnabled))};
 $('tlFollow').onclick=()=>{
  followPlayhead=!followPlayhead;$('tlFollow').setAttribute('aria-pressed',String(followPlayhead));
  if(followPlayhead){overviewHold=0;tlFollow()}
 };
 tlRuler().onpointerdown=e=>scrub(e);
 tlRuler().onkeydown=e=>{
  const d=playDuration(),t=PV.currentTime,step=e.shiftKey?1:.1;
  const dest={ArrowLeft:t-step,ArrowRight:t+step,Home:0,End:d}[e.key];
  if(dest===undefined||!d)return;e.preventDefault();e.stopPropagation();PV.currentTime=clamp(dest,0,d);
 };
 if('ResizeObserver' in window)new ResizeObserver(renderRuler).observe(tlRuler());
 else window.addEventListener('resize',renderRuler);
 const menus=[...$('tlbar').querySelectorAll('details')];
 menus.forEach(menu=>menu.querySelector('summary').addEventListener('click',()=>{
  menus.forEach(other=>{if(other!==menu)other.open=false});
 }));
 document.addEventListener('pointerdown',e=>menus.forEach(menu=>{if(!menu.contains(e.target))menu.open=false}));
 $('tlbar').addEventListener('keydown',e=>{
  if(e.key!=='Escape')return;
  const menu=menus.find(m=>m.open);if(menu){menu.open=false;menu.querySelector('summary').focus()}
 });
})();
async function loadWave(key){
 const p=$('wp_'+key);if(!p)return;
 const isM=key.indexOf('music')===0;
 WAVE[key]=null;p.setAttribute('d','');
 try{
  const r=await fetch('/wave?source='+(isM?'music&id='+encodeURIComponent(key.slice(6)):'video&id='+encodeURIComponent(key.slice(6)))),j=await r.json();
  if(j.error||!j.peaks||!j.peaks.length){renderTimeline();return}
  const pk=j.peaks,top=[],bot=[];
  for(let i=0;i<pk.length;i++){const h=Math.max(0.5,pk[i]*0.48),x=(i+0.5).toFixed(1);
   top.push(x+' '+(50-h).toFixed(1));bot.push(x+' '+(50+h).toFixed(1))}
  p.setAttribute('d','M'+top.join('L')+'L'+bot.reverse().join('L')+'Z');
  WAVE[key]={pps:j.pps};renderTimeline();
 }catch(e){}
}
function waveSvg(key,t0,t1){
 const w=WAVE[key];if(!w||!(t1>t0))return null;
 const s=document.createElementNS('http://www.w3.org/2000/svg','svg'),u=document.createElementNS('http://www.w3.org/2000/svg','use');
 s.setAttribute('viewBox',(t0*w.pps)+' 0 '+((t1-t0)*w.pps)+' 100');s.setAttribute('preserveAspectRatio','none');
 s.setAttribute('class','wave '+(key.indexOf('music')===0?'music':'video'));u.setAttribute('href','#wp_'+key);s.appendChild(u);return s;
}
function waveFill(lane,src,t0,t1){const s=waveSvg(src,t0,t1);if(s)lane.insertBefore(s,lane.firstChild)}
function waveInBar(bar,a0,b0,d,T){
 if(!bar||!T)return;
 const s=waveSvg('music_'+T.id,Math.max(0,a0)-T.delta,Math.min(d,b0)-T.delta);
 if(s){bar.insertBefore(s,bar.firstChild);const active=s.cloneNode(true);active.classList.add('played');bar.insertBefore(active,s.nextSibling)}}

/* ---------- selecting captions ---------- */
function pickCue(c,m,reveal){
 m=m||{};
 if(m.shift&&selAnchor&&cues.includes(selAnchor)){
  const a=cues.indexOf(selAnchor),b=cues.indexOf(c),lo=Math.min(a,b),hi=Math.max(a,b);
  if(!m.ctrl)selCues.clear();
  for(let k=lo;k<=hi;k++)selCues.add(cues[k]);
 }else if(m.ctrl){if(selCues.has(c))selCues.delete(c);else selCues.add(c);selAnchor=c}
 else{selCues.clear();selCues.add(c);selAnchor=c}
 paintSel();
 if(reveal&&!m.ctrl&&!m.shift){const r=$('cue'+cues.indexOf(c));if(r&&!$('tab_lyrics').hidden)r.scrollIntoView({block:'nearest'})}
}
function paintSel(){
 cues.forEach((c,i)=>{const r=$('cue'+i);if(!r)return;const on=selCues.has(c);r.classList.toggle('sel',on);const p=r.querySelector('.pick');if(p)p.checked=on});
 document.querySelectorAll('#laneL .bar.ln').forEach(b=>{const c=cues[+b.dataset.i];b.classList.toggle('sel',!!c&&selCues.has(c))});
 const n=selCues.size,bar=$('selbar');if(!bar)return;
 bar.hidden=!cues.length;$('selN').textContent=n+' selected';
 ['selNone','selDel','selEarlier','selLater'].forEach(id=>$(id).disabled=!n);
 $('selMerge').disabled=n<2;$('selAll').disabled=n===cues.length;
 const sl=$('selLook');sl.hidden=!LOOKS.length;sl.disabled=!n;
 renderTagChips();
 if(sl.options.length!==LOOKS.length+2){
  sl.innerHTML='<option value="">Look...</option><option value="0">Main</option>'+LOOKS.map((L,k)=>`<option value="${k+1}">Look ${k+1}</option>`).join('')}
}
const selList=()=>cues.filter(c=>selCues.has(c));
function buildTagSw(){
 const sw=$('tagSw');sw.innerHTML='<span style="color:var(--mut);margin-right:2px">Color:</span>';
 TAGS.forEach(col=>{const b=document.createElement('button');b.className='sec';b.style.background=col;b.title='Color the selected lines';b.onclick=()=>tagSel(col);sw.appendChild(b)});
 const x=document.createElement('button');x.className='sec';x.textContent='\u2715';x.title='Remove the color from the selected lines';
 x.style.cssText='width:18px;height:18px;font-size:10px;line-height:14px;color:#fff;background:transparent';x.onclick=()=>tagSel(null);sw.appendChild(x)}
function tagSel(col){
 if(!selCues.size){$('cnote').textContent='Select some lines first (drag a box on the timeline, or tick them), then pick a color.';return}
 pushHist();selList().forEach(c=>{if(col)c.tag=col;else delete c.tag});renderCues()}
function renderTagChips(){
 const m=new Map();cues.forEach(c=>{if(c.tag)m.set(c.tag,(m.get(c.tag)||0)+1)});
 const key=[...m].join('|');if(key===tagKey)return;tagKey=key;
 const box=$('tagChips');box.innerHTML='';
 m.forEach((n,col)=>{const b=document.createElement('button');b.textContent=n;b.style.background=col;
  b.title='Select all '+n+' lines of this color (Ctrl or Shift adds to the selection)';
  b.onclick=e=>{if(!(e.ctrlKey||e.shiftKey||e.metaKey))selCues.clear();cues.forEach(c=>{if(c.tag===col)selCues.add(c)});paintSel()};
  box.appendChild(b)})}
/* drag a box on the empty part of the Lines track to select every line it touches (Ctrl/Shift keeps the old selection); a plain click still moves the playhead */
function lineMarquee(e,lane){
 if(e.button!==0||timelineDragging)return;
 const x0=e.clientX,y0=e.clientY,add=e.ctrlKey||e.metaKey||e.shiftKey,base=add?new Set(selCues):new Set();
 const bars=[...lane.querySelectorAll('.bar.ln')].map(b=>({r:b.getBoundingClientRect(),c:cues[+b.dataset.i]}));
 let box=null,moved=false;
 const mv=ev=>{
  if(!moved){if(Math.hypot(ev.clientX-x0,ev.clientY-y0)<5)return;moved=true;box=document.createElement('div');document.body.appendChild(box)}
  const x1=Math.min(x0,ev.clientX),x2=Math.max(x0,ev.clientX),y1=Math.min(y0,ev.clientY),y2=Math.max(y0,ev.clientY);
  box.style.cssText=`position:fixed;left:${x1}px;top:${y1}px;width:${x2-x1}px;height:${y2-y1}px;border:1px dashed #facc15;background:rgba(250,204,21,.14);z-index:90;pointer-events:none`;
  selCues=new Set(base);bars.forEach(o=>{if(o.c&&o.r.right>=x1&&o.r.left<=x2&&o.r.bottom>=y1&&o.r.top<=y2)selCues.add(o.c)});
  paintSel()};
 timelinePointer(e,mv,()=>{if(box)box.remove();
  if(!moved){if(vdur())PV.currentTime=Math.min(laneTime(e),vdur());if(!add){selCues.clear();paintSel()}}},false)}
/* drag down the tick boxes in the list to tick (or untick) a run of lines */
(function(){
 const box=$('cues');
 box.addEventListener('pointerdown',e=>{
  const p=e.target.closest&&e.target.closest('.pick');if(!p)return;
  const i0=parseInt(p.closest('.cue').id.slice(3),10),on=!selCues.has(cues[i0]),seen=new Set([i0]);
  const mv=ev=>{const el=document.elementFromPoint(ev.clientX,ev.clientY),r=el&&el.closest&&el.closest('.cue');
   if(!r||!box.contains(r))return;const k=parseInt(r.id.slice(3),10);if(seen.has(k))return;seen.add(k);
   if(seen.size===2&&cues[i0]){if(on)selCues.add(cues[i0]);else selCues.delete(cues[i0])}
   const c=cues[k];if(!c)return;if(on)selCues.add(c);else selCues.delete(c);paintSel()};
  const up=()=>{window.removeEventListener('pointermove',mv);window.removeEventListener('pointerup',up)};
  window.addEventListener('pointermove',mv);window.addEventListener('pointerup',up)});
})();
document.addEventListener('keydown',e=>{
 if(!(e.ctrlKey||e.metaKey)||(e.key||'').toLowerCase()!=='a'||!cues.length)return;
 const t=e.target,tag=(t.tagName||'').toLowerCase();if(tag==='input'||tag==='textarea'||tag==='select')return;
 e.preventDefault();cues.forEach(c=>selCues.add(c));paintSel()});
$('selAll').onclick=()=>{cues.forEach(c=>selCues.add(c));paintSel()};
$('selNone').onclick=()=>{selCues.clear();paintSel()};
$('selDel').onclick=()=>{
 if(!selCues.size)return;pushHist();const n=selCues.size;
 cues=cues.filter(c=>!selCues.has(c));selCues.clear();renderCues();
 $('cnote').textContent=`Deleted ${n} line${n===1?'':'s'}. Ctrl+Z brings them back.`};
$('selMerge').onclick=()=>{
 const L=selList();if(L.length<2)return;pushHist();
 const first=L[0],m={start:Math.min(...L.map(c=>c.start)),end:Math.max(...L.map(c=>c.end)),
  text:L.map(c=>(c.text||'').trim()).filter(Boolean).join(' '),conf:L.some(c=>c.conf!=null)?Math.min(...L.map(c=>c.conf==null?100:c.conf)):undefined,v:first.v,src:first.src,tag:first.tag,o:first.o?Object.assign({},first.o):undefined};
 const at=cues.indexOf(first);cues=cues.filter(c=>!selCues.has(c));cues.splice(Math.min(at,cues.length),0,m);
 selCues.clear();selCues.add(m);selAnchor=m;renderCues();
 $('cnote').textContent=`Merged ${L.length} lines into one.`};
function shiftSel(d){
 const L=selList();if(!L.length)return;pushHist();
 d=Math.max(d,-Math.min(...L.map(c=>c.start)));
 L.forEach(c=>{c.start=+(c.start+d).toFixed(3);c.end=+(c.end+d).toFixed(3)});
 cues.sort((a,b)=>a.start-b.start);renderCues()}
$('selEarlier').onclick=()=>shiftSel(-0.1);
$('selLater').onclick=()=>shiftSel(0.1);
$('selLook').onchange=()=>{
 const v=$('selLook').value;$('selLook').value='';if(v==='')return;
 pushHist();selList().forEach(c=>{c.v=+v});renderCues()};
document.addEventListener('keydown',e=>{
 if(e.key!=='Escape'||!selCues.size)return;const t=e.target,tag=(t.tagName||'').toLowerCase();
 if(tag==='input'||tag==='textarea'||tag==='select')return;selCues.clear();paintSel()});

/* Typing in a line: keep the timeline bar, the list box and the quick editor in step with the preview. */
function syncCueText(c,src){
 const i=cues.indexOf(c);if(i<0)return;
 const bar=document.querySelector('#laneL .bar.ln[data-i="'+i+'"]');
 if(bar&&bar.lastElementChild){bar.lastElementChild.textContent=c.text||'';bar.title=c.text||''}
 const row=$('cue'+i),lt=row&&row.querySelector('textarea');
 if(lt&&lt!==src&&lt!==document.activeElement)lt.value=c.text;
 const q=$('qedit');
 if(qCue===c&&!q.hidden){const qt=q.querySelector('textarea');if(qt&&qt!==src&&qt!==document.activeElement)qt.value=c.text}
 /* editing a line's text means you looked at it: it counts as confirmed */
 if(c.conf!=null&&confLevel(c.conf)!=='high'){c.conf=100;c.chk='edited';if(bar)bar.classList.remove('cf-low','cf-medium');refreshBadge(c);renderConfSummary()}
}

/* ---------- one undo / redo history for every edit ----------
   Everything you can edit (lines and their times, styles, looks, video cuts, images, music position)
   is captured automatically. An edit becomes one undo step when it settles (typing and slider drags
   count as one), and a new click or key press always closes the previous step. */
var H={past:[],future:[],last:'',pend:'',pendAt:0,down:false,busy:false};
function getState(){return JSON.stringify({cues,S,LOOKS,vitems:vItems,layers,slows,highlights,endAtAudio,tk:{order:tkOrder,st:tkSt},adj:adjusts,mus:mTracks.map(T=>[T.id,T.trimS,T.trimE,T.delta,T.vol,T.fi||0,T.fo||0])})}
function syncUndoUi(){
 if(!H)return;
 ['undo','tlUndo'].forEach(id=>{const b=$(id);if(b)b.disabled=!H.past.length});
 ['redo','tlRedo'].forEach(id=>{const b=$(id);if(b)b.disabled=!H.future.length});
}
function toast(msg){
 const t=$('toast');t.textContent=msg;t.hidden=false;clearTimeout(toast.id);toast.id=setTimeout(()=>{t.hidden=true},1600)}
function histCommit(){
 const s=getState();if(s===H.last)return false;
 H.past.push(H.last);if(H.past.length>200)H.past.shift();
 H.future=[];H.last=s;H.pend=s;syncUndoUi();return true}
function flush(){if(H&&!H.busy)histCommit()}
function histReset(){try{H.past=[];H.future=[];H.last=H.pend=getState();syncUndoUi()}catch(e){}}
function applyState(str){
 const o=JSON.parse(str);
 const qi=qCue?cues.indexOf(qCue):-1,oi=openCue?cues.indexOf(openCue):-1,si=[...selCues].map(c=>cues.indexOf(c)).filter(i=>i>=0);
 const ae=document.activeElement,fr=ae&&ae.tagName==='TEXTAREA'&&ae.closest&&ae.closest('.cue');
 const focusIdx=fr?parseInt(fr.id.slice(3),10):-1;
 cues=o.cues;S=o.S;LOOKS=o.LOOKS;vItems=(o.vitems||[]).filter(i=>vsOf(i.vid));vItems.forEach(i=>i.track=videoTrack(i));sortItems();vidLoaded=vItems.length>0;syncPreviewEmpty();layers=o.layers;slows=o.slows||[];
 endAtAudio=o.endAtAudio!==false;highlightRestore(o.highlights);tkSet(o.tk);adjusts=(o.adj||[]).map(adjSane);adUid=Math.max(adUid,0,...adjusts.map(a=>+a.uid||0));if(!adjusts.some(a=>a.uid===selAdj))selAdj=-1;
 (o.mus||[]).forEach(a=>{const T=mTracks.find(t=>t.id===a[0]);if(T){T.trimS=a[1];T.trimE=a[2];T.delta=a[3];T.vol=a[4];T.fi=a[5]||0;T.fo=a[6]||0}});
 fit();
 if(curLook>=LOOKS.length)curLook=-1;
 if(selLayer>=layers.length)selLayer=layers.length-1;
 qCue=qi>=0?(cues[qi]||null):null;openCue=oi>=0?(cues[oi]||null):null;
 selCues=new Set(si.map(i=>cues[i]).filter(Boolean));
 syncMusUi();
 savePos();lcKey='';lcLinesKey='';
 refreshLooks();            /* style panel + lines + overlay + timeline + export state */
 renderAll();renderOverlay();PV.refresh();
 if(focusIdx>=0){const t=document.querySelector('#cue'+focusIdx+' textarea');if(t)t.focus()}
}
function histMove(from,to,word){
 flush();if(!from.length){toast('Nothing to '+word);return}
 to.push(H.last);H.last=from.pop();H.busy=true;
 try{applyState(H.last)}finally{H.busy=false}
 H.pend=getState();H.last=H.pend;syncUndoUi();toast((word==='undo'?'Undid':'Redid')+' last change');
}
function histUndo(){histMove(H.past,H.future,'undo')}
function histRedo(){histMove(H.future,H.past,'redo')}
(function(){
 const isText=t=>{const g=(t.tagName||'').toLowerCase();
  return g==='textarea'||(g==='input'&&!/^(range|checkbox|radio|button|color|file|submit)$/.test(t.type||'text'))};
 /* a new click / key press closes the previous edit as its own undo step */
 window.addEventListener('pointerdown',()=>{flush();H.down=true},true);
 ['pointerup','pointercancel','dragend','blur'].forEach(ev=>window.addEventListener(ev,()=>{H.down=false},true));
 window.addEventListener('click',()=>flush(),true);
 window.addEventListener('focusin',()=>flush(),true);   /* moving to another field closes the previous edit */
 window.addEventListener('keydown',e=>{
  const k=(e.key||'').toLowerCase();
  if((e.ctrlKey||e.metaKey)&&!e.altKey&&(k==='z'||k==='y')){
   e.preventDefault();
   if(k==='y'||e.shiftKey)histRedo();else histUndo();return}
  if(!isText(e.target)&&!e.ctrlKey&&!e.metaKey)flush();
 },true);
 /* catch-all: anything that changed (including results that arrive later, like new lyrics) */
 setInterval(()=>{
  if(H.busy||H.down||!PV.paused)return;
  if(Date.now()-lastInput>2000&&(H.skip=(H.skip||0)+1)%7)return;      /* nobody is touching anything: look 7x less often */
  const s=getState();
  if(s===H.last){H.pend=s;return}
  if(s!==H.pend){H.pend=s;H.pendAt=Date.now();return}
  if(Date.now()-H.pendAt>=450)histCommit();
 },150);
})();
/* ---------- click the number next to any slider to type an exact value (Enter to apply) ---------- */
(function(){
 function setup(o){
  if(o.dataset.typed)return;
  const lab=o.closest('label'),r=lab&&lab.querySelector('input[type=range]');
  if(!r)return;
  o.dataset.typed='1';o.contentEditable='true';o.spellcheck=false;
  o.setAttribute('inputmode','decimal');o.title='Click to type an exact value, then press Enter';
  let before='';
  o.addEventListener('focus',()=>{before=o.textContent;const g=document.createRange();g.selectNodeContents(o);const sl=getSelection();sl.removeAllRanges();sl.addRange(g)});
  o.addEventListener('keydown',e=>{
   e.stopPropagation();
   if(e.key==='Enter'){e.preventDefault();o.blur()}
   else if(e.key==='Escape'){e.preventDefault();o.textContent=before;o.blur()}});
  o.addEventListener('keyup',e=>e.stopPropagation());
  o.addEventListener('paste',e=>{e.preventDefault();const t=((e.clipboardData&&e.clipboardData.getData('text'))||'').replace(/[^0-9.\-]/g,'');document.execCommand('insertText',false,t)});
  o.addEventListener('blur',()=>{
   const sl=getSelection();if(sl)sl.removeAllRanges();
   const txt=o.textContent.trim();
   if(txt===before)return;
   const x=parseFloat(txt.replace(',','.'));
   if(!isFinite(x)){o.textContent=before;return}
   r.value=x;
   r.dispatchEvent(new Event('input',{bubbles:true}));
   o.textContent=r.value});
 }
 const scan=root=>{if(root.querySelectorAll)root.querySelectorAll('output').forEach(setup)};
 scan(document);
 new MutationObserver(ms=>{for(const m of ms)m.addedNodes.forEach(n=>{if(n.nodeType===1){if(n.tagName==='OUTPUT')setup(n);scan(n)}})})
  .observe(document.body,{childList:true,subtree:true});
})();

/* ---------- projects (.lyricsproj), auto-save, crash recovery and the export queue ---------- */
const PJ={name:'',savedSig:'',autoSig:'',busy:false};
const UI_IDS=['xmode','xplat','xres','xfps','xq','xbr','xenc','xname','xfx','xedit','mmode','slMode','lySearchTitle','lySearchArtist'];
function uiGet(){const o={};UI_IDS.forEach(id=>{const e=$(id);if(e)o[id]=e.type==='checkbox'?e.checked:e.value});return o}
function uiSet(o){
 UI_IDS.forEach(id=>{const e=$(id);if(!e||!(id in o))return;
  if(e.type==='checkbox')e.checked=!!o[id];else e.value=o[id];
  if(e.tagName==='SELECT')e.dispatchEvent(new Event('change',{bubbles:true}))});
 UI_IDS.forEach(id=>{const e=$(id);if(!e||!(id in o)||e.type==='checkbox'||e.tagName==='SELECT')return;e.value=o[id]});
 if($('xname')&&o.xname)$('xname').dataset.userEdited='1';
}
const sigNow=()=>getState()+JSON.stringify(uiGet());
const unprobed=i=>{const v=vsOf(i.vid);return !!v&&!v.probed};
const hasWork=()=>vItems.length>0||cues.length>0||mTracks.length>0;
function buildProject(){
 const used=new Set(vItems.map(i=>i.vid));
 return {app:'Sl-Envy',format:1,name:PJ.name,state:getState(),ui:uiGet(),
  videos:VS.filter(x=>used.has(x.id)&&x.probed).map(x=>({id:x.id,name:x.name})),
  music:mTracks.map(T=>({id:T.id,name:T.name})),
  images:layers.filter(L=>srv[L.uid]).map(L=>({uid:L.uid,sid:srv[L.uid],name:L.name})),
  curMus:curMus,cuesFromMusic:cuesFromMusic,cuesTrack:cuesTrack,ncues:cues.length}}
// Capture the original blank edit, so New project clears media and all timeline
// content without inheriting settings/keyframes from the previously open edit.
const PJ_EMPTY_STATE=getState();
const clockStr=t=>new Date(t).toLocaleTimeString([],{hour:'2-digit',minute:'2-digit'});
function pjNote(msg,err){const n=$('pjNote');n.className=err?'note err':'note';n.textContent=msg||''}

/* auto-save: every minute, only while there are unsaved changes */
async function autoSave(){
 if(PJ.busy||!hasWork())return;
 const sig=sigNow();
 if(sig===PJ.savedSig){if(PJ.autoSig){PJ.autoSig='';fetch('/autosave-clear',{method:'POST'}).catch(()=>{});$('autoNote').textContent=''}return}
 if(sig===PJ.autoSig||vItems.some(unprobed))return;
 try{
  const r=await fetch('/autosave',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({project:buildProject()})});
  if((await r.json()).ok){PJ.autoSig=sig;$('autoNote').textContent='Auto-saved '+clockStr(Date.now())}
 }catch(e){}
}
setInterval(autoSave,60000);
window.addEventListener('pagehide',()=>{try{
 if(!hasWork()||PJ.busy||vItems.some(unprobed))return;
 const sig=sigNow();if(sig===PJ.savedSig||sig===PJ.autoSig)return;
 navigator.sendBeacon('/autosave',new Blob([JSON.stringify({project:buildProject()})],{type:'text/plain'}))}catch(e){}});

async function saveProject(name){
 name=(name||'').trim();
 if(!name){pjNote('Type a name for the project first.',true);return false}
 if(!hasWork()){pjNote('There is nothing to save yet.',true);return false}
 // Save As should never silently replace a different existing project.
 if(name.toLowerCase()!==PJ.name.toLowerCase()){
  try{const r=await fetch('/proj-list'),j=await r.json();
   if(r.ok&&(j.items||[]).some(p=>p.name.toLowerCase()===name.toLowerCase())&&
      !confirm('A project named "'+name+'" already exists. Replace that saved project?'))return false;
  }catch(e){}
 }
 if(vItems.some(unprobed)){pjNote('A video is still being sent to the editor. Try again in a moment.',true);return false}
 try{await Promise.all(layers.map(L=>upl[L.uid]).filter(Boolean))}catch(e){}
 PJ.busy=true;pjNote('Saving...');
 try{
  const nameBeforeSave=PJ.name;
  PJ.name=name;const sig=sigNow();
  const r=await fetch('/proj-save',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({name:name,project:buildProject()})});
  const j=await r.json();if(j.error)throw new Error(j.error);
  const previousWorkflowProject=nameBeforeSave;
  PJ.name=j.name;PJ.savedSig=sig;PJ.autoSig='';$('autoNote').textContent='';
  if(window.slWorkflowProjectRenamed)window.slWorkflowProjectRenamed(previousWorkflowProject,PJ.name);
  pjNote('Saved "'+j.name+'" ('+(j.size/1048576).toFixed(1)+' MB).'+(j.missing&&j.missing.length?' Not included (no longer on the server): '+j.missing.join(', ')+'.':''));
  toast('Project saved');return true
 }catch(e){pjNote('Could not save: '+e.message,true);return false}
 finally{PJ.busy=false;pjList()}
}
async function pjList(){
 const box=$('pjList');let j;
 try{const r=await fetch('/proj-list');j=await r.json();if(!r.ok)throw new Error('Could not read project list')}
 catch(e){box.textContent='Could not read the projects folder.';return}
 box.replaceChildren();$('pjCount').textContent=j.items.length+' saved';
 if(!j.items.length){const d=document.createElement('div');d.className='note';d.textContent='No projects saved yet. Choose New empty project or drop a video here.';box.appendChild(d);return}
 j.items.forEach(p=>{
  const row=document.createElement('div');row.className='pjrow'+(PJ.name===p.name?' current':'');
  const label=document.createElement('div');label.className='pjn';
  const title=document.createElement('b');title.textContent=p.name;
  const meta=document.createElement('span');meta.textContent=new Date(p.mtime*1000).toLocaleString()+' · '+(p.size/1048576).toFixed(1)+' MB';
  label.append(title,meta);
  if(PJ.name===p.name){const current=document.createElement('div');current.className='pjcurrent';current.textContent='Currently open';label.append(current)}
  const actions=document.createElement('div');actions.className='pjactions';
  const mk=(text,handler)=>{const b=document.createElement('button');b.className='sec';b.type='button';b.textContent=text;b.onclick=handler;actions.append(b)};
  mk('Open',()=>openProject(p.name));
  mk('Rename',()=>renameProject(p.name));
  mk('Delete',async()=>{
   if(!confirm('Move "'+p.name+'" to the Recycle Bin?'))return;
   try{const r=await fetch('/proj-delete',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({name:p.name})});
    const d=await r.json();if(!r.ok||d.error)throw new Error(d.error||'Delete failed');
    if(PJ.name===p.name){PJ.savedSig='';pjNote('Deleted the saved copy. Your current edit remains open; save it under a new name.')}
    await pjList()}
   catch(e){pjNote(e.message,true)}
  });
  row.append(label,actions);box.append(row)
 });
}
async function renameProject(oldName){
 if(PJ.busy)return;
 const desired=prompt('Rename project "'+oldName+'" to:',oldName);
 if(desired===null||!desired.trim()||desired.trim()===oldName)return;
 PJ.busy=true;
 try{
  const r=await fetch('/proj-rename',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({old:oldName,new:desired.trim()})});
  const j=await r.json();if(!r.ok||j.error)throw new Error(j.error||'Rename failed');
  if(PJ.name===oldName){PJ.name=j.name;$('pjName').value=j.name;
   if(window.slWorkflowProjectRenamed)window.slWorkflowProjectRenamed(oldName,j.name)}
  pjNote('Renamed "'+oldName+'" to "'+j.name+'".');await pjList()
 }catch(e){pjNote('Could not rename: '+e.message,true)}
 finally{PJ.busy=false}
}
function pjVideoName(file){return (file.name||'New video').replace(/\.[^/.]+$/,'').replace(/[_-]+/g,' ').trim()||'New project'}
async function pjUniqueName(preferred){
 const r=await fetch('/proj-list');if(!r.ok)throw new Error('Could not check project names.');
 const j=await r.json(),reserved=new Set((j.items||[]).map(x=>x.name.toLowerCase()));
 const clean=(preferred||'Untitled project').trim().replace(/[<>:"/\\|?*\x00-\x1f]/g,'_').replace(/[. ]+$/,'').slice(0,74)||'Untitled project';
 let candidate=clean,n=2;
 while(reserved.has(candidate.toLowerCase()))candidate=clean+' ('+(n++)+')';
 return candidate;
}
async function newProject(files){
 if(PJ.busy)return;
 if(hasWork()&&!confirm('Create a new project? This closes the current edit. Unsaved changes will be lost.'))return;
 const video=(files||[]).find(f=>f.type.startsWith('video/')||/\.(mp4|mov|webm|mkv|avi|m4v)$/i.test(f.name));
 if(files&&files.length&&!video){pjNote('Drop a video file (such as an MP4).',true);return}
 PJ.busy=true;
 try{
  const typed=(!($('projdlg').hidden)&&$('pjName').value.trim()!==PJ.name)?$('pjName').value.trim():'';
  const suggested=video?pjVideoName(video):'Untitled project';
  const name=await pjUniqueName(typed||suggested);
  // Reuse the exact reset path used when opening a saved project.
  const blank={state:PJ_EMPTY_STATE,ui:uiGet(),videos:[],music:[],images:[],curMus:0};
  await restoreProject(blank,async()=>null,null);
  vidFile=null;vidCount=0;PJ.name=name;PJ.savedSig='';PJ.autoSig='';
  $('pjName').value=name;$('projname').textContent=name;
  const r=await fetch('/proj-save',{method:'POST',headers:{'Content-Type':'application/json'},
   body:JSON.stringify({name,project:buildProject()})});
  const reply=await r.json();if(!r.ok||reply.error)throw new Error(reply.error||'Could not save the new project');
  PJ.savedSig=sigNow();$('autoNote').textContent='';
  closeProj();toast('Created project: '+name);
  if(video){
   vidFile=video;vidCount=1;await addVideo(video,0,true);
   // Video probe/upload is asynchronous. Save the media-containing project
   // after probe completion rather than leaving an empty saved placeholder.
   let ready=false;
   for(let n=0;n<80;n++){
    if(!vItems.length)break;
    if(!vItems.some(unprobed)){ready=true;break}
    await new Promise(done=>setTimeout(done,250));
   }
   PJ.busy=false;
   if(ready)await saveProject(name);
   else toast('Video is still processing; use Ctrl+S when it finishes.');
  }
 }catch(e){pjNote('Could not create project: '+e.message,true);openProj()}
 finally{PJ.busy=false}
}
async function restoreProject(P,src,attach){
 const o=JSON.parse(P.state);
 PV.pause();resetVideos();
 while(mTracks.length)await removeTrack(mTracks.length-1);
 Object.keys(imgEls).forEach(k=>{try{imgEls[k].remove()}catch(e){}delete imgEls[k]});
 Object.keys(srv).forEach(k=>delete srv[k]);Object.keys(upl).forEach(k=>delete upl[k]);
 layers=[];cues=[];selLayer=-1;adjusts=[];selAdj=-1;tkSet(null);
 await Promise.all([window._dropP,new Promise(r=>setTimeout(r,250))]);
 const miss=[];let first=null;
 probed=true;                       /* the saved timing is used: no automatic re-alignment */
 for(const v of P.videos||[]){
  try{
   $('vnote').className='note busy';$('vnote').textContent='Loading "'+v.name+'"...';
   let att=null;
   if(attach&&v.member){try{att=await attach(v)}catch(e){att=null}}      /* fast path: the server opens it straight from the project */
   if(att){const vs=await loadRemote(v,att);if(!first)first={name:v.name};await probeVideo(vs,att);continue}
   const f=await src(v);if(!f){miss.push(v.name);continue}
   const vs=await loadSource(f,v.id);if(!first)first=f;
   await probeVideo(vs);
  }catch(e){miss.push(v.name)}
 }
 for(const m of P.music||[]){
  try{const f=await src(m);if(!f){miss.push(m.name);continue}await setMusic(f,false,{noAlign:true,id:m.id})}catch(e){miss.push(m.name)}
 }
 const imgUrl={};
 for(const im of P.images||[]){
  try{const f=await src(im);if(!f)continue;imgUrl[im.uid]=URL.createObjectURL(f);uploadImage(f,im.uid)}catch(e){miss.push(im.name)}
 }
 o.layers=(o.layers||[]).filter(L=>imgUrl[L.uid]).map(L=>Object.assign(L,{url:imgUrl[L.uid]}));
 vidFile=first;vidCount=1;
 vUid=Math.max(vUid,0,...(o.vitems||[]).map(i=>+i.uid||0));
 uidN=Math.max(uidN,0,...o.layers.map(L=>+L.uid||0));
 slUid=Math.max(slUid,0,...(o.slows||[]).map(x=>+x.uid||0));
 applyState(JSON.stringify(o));
 curMus=Math.min(Math.max(0,+P.curMus||0),Math.max(0,mTracks.length-1));
 if(P.cuesFromMusic&&mTracks.some(T=>T.id===P.cuesTrack)){cuesFromMusic=true;cuesTrack=P.cuesTrack}
 syncMusUi();if(mTracks.length)useTrack(curMus);
 uiSet(P.ui||{});
 $('projname').textContent=first?first.name+(VS.length>1?' + '+(VS.length-1)+' more':''):'No video loaded';
 $('vnote').className='note';$('vnote').textContent='';
 if(vidLoaded)PV.currentTime=0.01;
 refreshExport();renderAll();renderOverlay();histReset();
 return miss;
}
async function openProject(name){
 if(PJ.busy)return;
 const auto=name==='__autosave__';
 if(!auto&&hasWork()&&sigNow()!==PJ.savedSig&&!confirm('Opening a project replaces what is open now, and it has unsaved changes. Continue?'))return;
 PJ.busy=true;pjNote('Opening... (videos are loaded back into the editor, this can take a moment)');
 try{
  const r=await fetch('/proj-open',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({name:name})});
  const j=await r.json();if(j.error)throw new Error(j.error);
  const src=async rec=>{
   if(!rec.member)return null;
   const fr=await fetch('/proj-media?proj='+encodeURIComponent(name)+'&m='+encodeURIComponent(rec.member));
   if(!fr.ok)throw new Error('Could not read "'+rec.name+'" from the project.');
   const b=await fr.blob();return new File([b],rec.name,{type:b.type})};
  const attach=async rec=>{
   const ar=await fetch('/proj-attach',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({proj:name,member:rec.member,id:rec.id,name:rec.name})});
   const aj=await ar.json();if(!ar.ok||aj.error)throw new Error(aj.error||'attach failed');return aj};
  const miss=await restoreProject(j.project,src,attach);
  PJ.name=auto?(j.project.name||''):name;PJ.savedSig=auto?'':sigNow();PJ.autoSig='';
  closeProj();
  toast(miss.length?'Opened. Missing: '+miss.join(', '):(auto?'Your unsaved work is back':'Project opened'));
 }catch(e){pjNote('Could not open: '+e.message,true)}
 finally{PJ.busy=false}
}
function openProj(info){
 $('projdlg').hidden=false;pjNote('');
 $('pjName').value=PJ.name||(vidFile?vidFile.name.replace(/[.][^.]*$/,''):'');
 $('pjRecover').hidden=!info;
 if(info){
  const when=info.saved?new Date(info.saved*1000).toLocaleString():'earlier';
  $('pjRecTxt').textContent='Unsaved work from your last session was found (auto-saved '+when+(info.name?', "'+info.name+'"':'')+', '+info.videos+' video'+(info.videos===1?'':'s')+', '+info.lines+' lyric line'+(info.lines===1?'':'s')+'). Restore it?'}
 pjList();
}
function closeProj(){$('projdlg').hidden=true}
$('projBtn').onclick=()=>openProj();
$('pjClose').onclick=closeProj;
$('pjSave').onclick=()=>saveProject($('pjName').value);
$('pjNew').onclick=()=>newProject([]);
$('pjNewVideo').onclick=()=>$('pjNewVideoFile').click();
$('pjNewVideoFile').onchange=()=>{const files=[...$('pjNewVideoFile').files];$('pjNewVideoFile').value='';if(files.length)newProject(files)};
/* External-file drag creates a project only when dropped on the project
   area or the empty preview. Internal Medal clip dragging stays untouched. */
(()=>{
 const dz=$('pjDropZone');
 const filesDragged=e=>!!e.dataTransfer&&Array.from(e.dataTransfer.types||[]).includes('Files');
 const videoDrop=(e,target)=>{
  if(!filesDragged(e))return;
  e.preventDefault();e.stopPropagation();e.dataTransfer.dropEffect='copy';
  target.classList.add('pjdrop-active');
 };
 dz.addEventListener('dragover',e=>videoDrop(e,dz));
 dz.addEventListener('dragleave',()=>dz.classList.remove('pjdrop-active'));
 dz.addEventListener('drop',e=>{if(!filesDragged(e))return;e.preventDefault();e.stopPropagation();dz.classList.remove('pjdrop-active');newProject([...e.dataTransfer.files])});
 dz.addEventListener('click',()=>$('pjNewVideoFile').click());
 dz.addEventListener('keydown',e=>{if(e.key==='Enter'||e.key===' '){e.preventDefault();$('pjNewVideoFile').click()}});
 const empty=$('empty');
 if(empty){
  empty.addEventListener('dragover',e=>{if(filesDragged(e)){e.preventDefault();e.stopPropagation();e.dataTransfer.dropEffect='copy'}});
  empty.addEventListener('drop',e=>{if(!filesDragged(e))return;e.preventDefault();e.stopPropagation();newProject([...e.dataTransfer.files])});
 }
})();
$('pjName').addEventListener('keydown',e=>{e.stopPropagation();if(e.key==='Enter')saveProject($('pjName').value)});
$('pjName').addEventListener('keyup',e=>e.stopPropagation());
$('pjRestore').onclick=()=>openProject('__autosave__');
$('pjDiscard').onclick=()=>{fetch('/autosave-clear',{method:'POST'}).catch(()=>{});$('pjRecover').hidden=true;pjNote('The auto-saved copy was discarded.')};
$('pjOpenFile').onclick=()=>$('pjFile').click();
$('pjFile').onchange=async()=>{
 const f=$('pjFile').files[0];$('pjFile').value='';if(!f)return;
 pjNote('Reading "'+f.name+'"...');
 try{const r=await fetch('/proj-upload',{method:'POST',body:f,headers:{'X-Filename':encodeURIComponent(f.name)}});
  const j=await r.json();if(j.error)throw new Error(j.error);await pjList();await openProject(j.name)}
 catch(e){pjNote(e.message,true)}};
document.addEventListener('keydown',e=>{
 if(e.key==='Escape'&&!$('projdlg').hidden){closeProj();return}
 if((e.ctrlKey||e.metaKey)&&!e.shiftKey&&!e.altKey&&String(e.key).toLowerCase()==='s'){
  e.preventDefault();if(!hasWork())return;
  if(PJ.name)saveProject(PJ.name).then(ok=>{if(ok)toast('Saved "'+PJ.name+'"')});else openProj()}});
setTimeout(async()=>{try{const j=await(await fetch('/autosave-info')).json();if(j.exists&&!hasWork())openProj(j)}catch(e){}},700);

/* ---------- lightweight project workflow checklist (local only, never alters the edit) ---------- */
(()=>{
 const dlg=$('workflowDlg'),btn=$('workflowBtn'),list=$('workflowItems');
 if(!dlg||!btn||!list)return;
 const stages=[
  ['Before editing',[
   'Create the project folder and six subfolders',
   'Move the source clips, song, and images into their folders',
   'Import clips and the song through Media',
   'Save PROJECT_Name_v01.lyricsproj',
   'Enable Lite Mode if playback is struggling']],
  ['Editing',[
   'Arrange video clips and remove unwanted sections',
   'Split clips around important kills and music beats',
   'Use Close gaps and check the complete timeline',
   'Generate or import lyrics, then tidy their timings',
   'Apply a reusable look in Style',
   'Add lyric animations in Animate',
   'Add Video FX, adjustment layers, and slow motion where needed']],
  ['Before finishing',[
   'Verify video order and remove unintended gaps',
   'Check lyric spelling, alignment, and synchronization',
   'Download the final .srt and save the .lyricsproj',
   'Review Preview export for captions, effects, and motion blur',
   'Export the approved video into 06_Exports',
   'Play the exported video and confirm everything works']]
 ];
 const all=stages.flatMap(g=>g[1]);let checks=[],key='';
 // Carry the checklist forward when an untitled edit is first saved.
 window.slWorkflowProjectRenamed=(oldName,newName)=>{
  const oldKey='sl-envy-workflow-v2011:'+(oldName||'unsaved').trim().toLowerCase().slice(0,100);
  const newKey='sl-envy-workflow-v2011:'+(newName||'unsaved').trim().toLowerCase().slice(0,100);
  if(oldKey===newKey)return;
  try{const value=localStorage.getItem(oldKey);
   if(value&&!localStorage.getItem(newKey))localStorage.setItem(newKey,value)
  }catch(e){}
 };
 const projectKey=()=>{
  const name=(PJ.name||$('pjName')?.value||'unsaved').trim().toLowerCase();
  return 'sl-envy-workflow-v2011:'+name.slice(0,100);
 };
 function save(){try{localStorage.setItem(key,JSON.stringify(checks))}catch(e){}}
 function refresh(){
  const n=checks.filter(Boolean).length;
  $('workflowLabel').textContent=n+' of '+all.length+' completed';
  $('workflowFill').style.width=(100*n/all.length)+'%';
 }
 function open(){
  key=projectKey();
  try{checks=JSON.parse(localStorage.getItem(key)||'[]')}catch(e){checks=[]}
  if(!Array.isArray(checks))checks=[];
  list.replaceChildren();let idx=0;
  for(const [stage,items] of stages){
   const section=document.createElement('section');section.className='workflow-stage';
   const title=document.createElement('h4');title.textContent=stage;section.appendChild(title);
   for(const text of items){
    const j=idx++;
    const label=document.createElement('label');
    const cb=document.createElement('input');cb.type='checkbox';cb.checked=!!checks[j];
    cb.addEventListener('change',()=>{checks[j]=cb.checked;save();refresh()});
    const span=document.createElement('span');span.textContent=text;
    label.append(cb,span);section.appendChild(label);
   }
   list.appendChild(section);
  }
  refresh();dlg.hidden=false;btn.closest('details')?.removeAttribute('open');
  $('workflowClose').focus({preventScroll:true});
 }
 function close(){dlg.hidden=true;btn.focus({preventScroll:true})}
 btn.addEventListener('click',open);
 $('workflowClose').addEventListener('click',close);
 dlg.addEventListener('pointerdown',e=>{if(e.target===dlg)close()});
 document.addEventListener('keydown',e=>{if(e.key==='Escape'&&!dlg.hidden){e.stopImmediatePropagation();close()}},true);
 $('workflowReset').addEventListener('click',()=>{
  if(!confirm('Reset all checklist items for this project?'))return;
  checks=[];save();list.querySelectorAll('input').forEach(i=>i.checked=false);refresh();
 });
 $('workflowCopy').addEventListener('click',()=>{
  let j=0;const lines=[];
  for(const [title,items] of stages){lines.push(title.toUpperCase());
   for(const item of items)lines.push('- ['+(checks[j++]?'x':' ')+'] '+item);
   lines.push('');
  }
  const value=lines.join('\n');
  if(navigator.clipboard&&navigator.clipboard.writeText){navigator.clipboard.writeText(value).then(()=>toast('Checklist copied')).catch(()=>toast('Select checklist text to copy'))}
  else toast('Clipboard access is unavailable in this window');
 });
})();

/* ---------- export queue ---------- */
const QA={native:[0,0,'Same as the editor',''],'16x9':[1920,1080,'YouTube 16:9','_16x9'],'9x16':[1080,1920,'Shorts / TikTok / Reels 9:16','_9x16'],'1x1':[1080,1080,'Square 1:1','_1x1'],'4x5':[1080,1350,'Portrait 4:5','_4x5']};
const Q={jobs:[],running:false,stop:false};
const QSCALE=['size','outline','shadow','glow','lneon','ledge'];
/* text sizes are a share of the frame HEIGHT: in another shape they are scaled so the lyrics keep the same width on screen */
function qScaled(obj,f){const o=Object.assign({},obj||{});if(Math.abs(f-1)<1e-6)return o;
 QSCALE.forEach(k=>{const n=parseFloat(o[k]);if(isFinite(n)&&o[k]!==''&&o[k]!==null)o[k]=+(n*f).toFixed(3)});return o}
const qCan=()=>{const need=$('xmode').value==='lyrics';return !!((!need||cues.length)&&vidFile&&vidLoaded)};
function qMsg(t){const n=$('qMsg');n.hidden=!t;n.textContent=t||''}
function qRender(){
 const box=$('qList');box.innerHTML='';
 Q.jobs.forEach((j,i)=>{
  const row=document.createElement('div');row.className='qrow '+j.status;
  const n=document.createElement('span');n.className='qn';n.textContent=j.base+'.mp4 - '+j.label;
  const st=document.createElement('span');st.className='qs';
  st.textContent={waiting:'Waiting',running:(j.msg||'Rendering')+' '+Math.floor(j.pct*100)+'%',done:'Done',error:'Failed: '+j.msg,cancelled:'Cancelled'}[j.status];
  row.appendChild(n);row.appendChild(st);
  if(j.status==='done'&&j.path){const a=document.createElement('a');a.href='/file?path='+encodeURIComponent(j.path)+'&dl=1';a.download=j.base+'.mp4';a.textContent='Save a copy';a.className='sec';a.title='Also in '+j.path;row.appendChild(a)}
  if(j.status==='waiting'&&!Q.running){const b=document.createElement('button');b.className='sec';b.textContent='Remove';b.onclick=()=>{Q.jobs.splice(i,1);qSync()};row.appendChild(b)}
  box.appendChild(row)})
}
function qSync(){
 const w=Q.jobs.some(j=>j.status==='waiting');
 $('qRun').disabled=Q.running||!w;$('qRun').textContent=Q.running?'Running...':'Run queue';
 $('qStop').hidden=!Q.running;$('qClear').disabled=Q.running||!Q.jobs.length;
 $('qAdd').disabled=!qCan();
 if(Q.running)$('export').disabled=$('renderPreview').disabled=true;
 qRender();
}
{const _re=refreshExport;refreshExport=function(){_re.apply(this,arguments);try{qSync()}catch(e){}}}
$('qAdd').onclick=async()=>{
 const v=PV,pw=v.videoWidth,ph=v.videoHeight;
 if(!qCan()||!pw||!ph){qMsg('Load a video'+($('xmode').value==='lyrics'?' and make the lyrics':'')+' first.');return}
 qMsg('');
 try{await Promise.all(layers.map(L=>upl[L.uid]).filter(Boolean))}catch(e){}
 if(VS.some(x=>!x.probed&&vItems.some(i=>i.vid===x.id))){qMsg('A video is still being sent to the editor. Try again in a moment.');return}
 const key=$('qAspect').value,A=QA[key],fit=$('qFit').value;
 const w=key==='native'?pw:A[0],h=key==='native'?ph:A[1],f=(w/pw)/(h/ph);
 const withLyrics=$('xmode').value==='lyrics'&&tkVis('text'),useFx=$('xfx').checked,useEdits=$('xedit').checked;
 const fallback=vidFile.name.replace(/[.][^.]*$/,'')+(withLyrics?'_lyrics':'_clean');
 const raw=(($('xname').value||'').trim()||fallback).replace(/[.]mp4$/i,'').replace(/[<>:"/|?*]/g,'_').replace(/[. ]+$/,'').slice(0,100)||fallback;
 let base=raw+A[3],k=2;while(Q.jobs.some(j=>j.base===base))base=raw+A[3]+'_'+(k++);
 const body={cues:cues.map(c=>({start:c.start,end:c.end,text:c.text,ov:key==='native'?ovOf(c):qScaled(ovOf(c),f),kf:KF.textTracks(c)})),
  style:key==='native'?S:qScaled(S,f),width:w,height:h,duration:fullDuration(),endAt:playDuration(),canvas:key!=='native',fill:key!=='native'&&fit==='fill',
  images:tkImages().map(L=>({id:srv[L.uid],start:L.start,end:L.end,x:L.x,y:L.y,size:L.size,opacity:L.opacity,rot:L.rot,fade:L.fade,blur:L.blur||0,glow:L.glow||0,glowColor:L.glowColor||'#a855f7',kf:L.kf})),
  vitems:vItems.map(i=>{const q=itFade(i);return{uid:i.uid,vid:i.vid,a:i.a,b:i.b,at:i.at,track:videoTrack(i),fi:q[0],fo:q[1],mute:!!i.mute||tkMuted('video')}}),
  slowMode:$('slMode')?$('slMode').value:'flow',
  slows:slows.map(x=>({start:x.start,end:x.end,speed:x.speed})),
  cuts:visibleCutRanges(),adjusts:tkAdjusts(),
  music:musLoaded?{mode:$('mmode').value,tracks:mTracks.map(T=>{const q=trFade(T);return{id:T.id,delta:T.delta,vol:(tkVis('audio')&&!tkMuted('audio'))?T.vol:0,trimS:T.trimS,trimE:T.trimE,fi:q[0],fo:q[1],dur:T.dur}})}:{mode:'off'}};
 const headers={'X-Filename':encodeURIComponent(vidFile.name),'X-Output-Name':encodeURIComponent(base),'X-Saved':'1','X-Lyrics':withLyrics?'1':'0','X-Effects':useFx?'1':'0','X-Edits':useEdits?'1':'0','X-Encoder':$('xenc').value,'X-Quality':$('xq').value,'X-OutHeight':key==='native'?$('xres').value:'0','X-Bitrate':$('xbr').value,'X-Platform':$('xplat').value,'X-Fps':$('xfps').value};
 Q.jobs.push({base:base,label:A[2]+(key!=='native'&&fit==='fill'?', filled':'')+' '+w+'x'+h,status:'waiting',pct:0,msg:'',body:JSON.stringify(body),headers:headers,path:''});
 qSync();
};
async function qOne(j){
 j.status='running';j.pct=0;j.msg='Preparing';qSync();let timer=null;
 try{
  const br=await fetch('/begin-export',{method:'POST',cache:'no-store'});
  const bj=await br.json();if(!br.ok||bj.error)throw new Error(bj.error||'Could not start.');
  if(!tkVis('video'))throw new Error('The Video track is hidden. Show it to export the picture.');
  if(VS.some(x=>!x.probed&&vItems.some(i=>i.vid===x.id)))throw new Error('A video is still being sent to the editor.');
  let r=await fetch('/state',{method:'POST',headers:{'Content-Type':'application/json'},body:j.body});
  let x=await r.json();if(x.error)throw new Error(x.error);
  timer=setInterval(async()=>{try{const p=await(await fetch('/progress',{cache:'no-store'})).json();
   j.pct=Math.max(0,Math.min(1,p.frac||0));j.msg=p.stage||'Rendering';qRender()}catch(e){}},700);
  EXPORTING=true;
  r=await fetch('/export',{method:'POST',body:null,headers:j.headers});
  x=await r.json();if(x.error)throw new Error(x.error);
  j.status='done';j.pct=1;j.path=x.path;if(x.warning)j.msg=x.warning;
 }catch(e){
  const c=Q.stop||/cancel/i.test(e.message||'');
  j.status=c?'cancelled':'error';j.msg=e.message||'';
 }
 clearInterval(timer);EXPORTING=false;qSync();
}
async function qRun(){
 if(Q.running||$('export').dataset.busy||!Q.jobs.some(j=>j.status==='waiting'))return;
 if($('export').dataset.busy){qMsg('A normal export is running. Wait for it to finish first.');return}
 qMsg('');Q.running=true;Q.stop=false;qSync();
 for(const j of Q.jobs){if(Q.stop)break;if(j.status!=='waiting')continue;await qOne(j)}
 Q.running=false;qSync();refreshExport();
 const d=Q.jobs.filter(j=>j.status==='done').length;
 toast(Q.stop?'Queue stopped':'Queue finished: '+d+' video'+(d===1?'':'s')+' exported');
 if(d)qMsg('The finished videos are in your LyricsSRT folder (use Save a copy to put one somewhere else).');
}
$('qRun').onclick=qRun;
$('qStop').onclick=async()=>{Q.stop=true;$('qStop').disabled=true;try{await fetch('/cancel',{method:'POST',cache:'no-store'})}catch(e){}$('qStop').disabled=false};
$('qClear').onclick=()=>{if(!Q.running){Q.jobs=[];qMsg('');qSync()}};
qSync();
buildTagSw();histReset();paintSel();
buildPanel();refreshFeatureJump();fit();refreshLooks();loop();histReset();
/* ---------- tracks: lock guards for every editing entry point (buttons, shortcuts, menus, drags) ---------- */
(function(){
 const guardEl=(id,kind,props)=>{const el=$(id);if(!el)return;(props||['onclick']).forEach(p=>{if(typeof el[p]==='function')el[p]=tkGuard(kind,el[p])})};
 ['tlSplit','tlDel','tlJoin','tlReset','tlGaps','tlSplitAud','tlAddVid','slAdd','slDel'].forEach(id=>guardEl(id,'video'));
 ['slSpeed','vfi','vfo'].forEach(id=>guardEl(id,'video',['onchange','oninput']));
 ['mAdd','mTrim','mReset','mRemove','mAlign','mLyrics'].forEach(id=>guardEl(id,'audio'));
 ['mvol','mdelta'].forEach(id=>guardEl(id,'audio',['onchange','oninput']));
 ['imgAdd'].forEach(id=>guardEl(id,'image'));
 ['selDel','selMerge','selEarlier','selLater'].forEach(id=>guardEl(id,'text'));
 guardEl('selLook','text',['onchange']);
 vDown=tkGuard('video',vDown,function(ev){ev.stopPropagation();scrub(ev)});
 openVidMenu=tkGuard('video',openVidMenu);openSlowMenu=tkGuard('video',openSlowMenu);
 addSlow=tkGuard('video',addSlow);removeSlow=tkGuard('video',removeSlow);closeGap=tkGuard('video',closeGap);
 openMusMenu=tkGuard('audio',openMusMenu);
 dragBar=tkGuard('image',dragBar,function(e){e.stopPropagation();scrub(e)});
 dragImage=tkGuard('image',dragImage,function(e){e.preventDefault();e.stopPropagation()});
 lineMarquee=tkGuard('text',lineMarquee,function(e){scrub(e)});
 $('adjAdd').onclick=()=>addAdjust();
 renderTimeline();
})();

</script>
<script>
(function(){
  function paint(el){
    var min=+el.min||0, max=+el.max||100, v=+el.value;
    el.style.setProperty('--p', ((v-min)/(max-min)*100)+'%');
  }
  document.querySelectorAll('input[type=range]').forEach(function(el){
    paint(el);
    el.addEventListener('input', function(){ paint(el); });
  });
  new MutationObserver(function(ms){
    ms.forEach(function(m){
      m.addedNodes.forEach(function(n){
        if (n.nodeType !== 1) return;
        if (n.matches && n.matches('input[type=range]')) paint(n);
        if (n.querySelectorAll) n.querySelectorAll('input[type=range]').forEach(paint);
      });
    });
  }).observe(document.body, {childList:true, subtree:true});
})();
</script>

<script>
/* LYRICS_STUDIO_TOOLTIPS_V2 */
(() => {
  'use strict';
  const labels = {
    tlSplit: 'Split video clip at the playhead (S)',
    tlDel: 'Delete or restore the clip under the playhead (D)',
    tlJoin: 'Join the clip under the playhead with the next clip',
    tlReset: 'Reset all video cuts and joins',
    tlGaps: 'Close all gaps between video clips',
    tlSplitAud: 'Split the selected clip audio into its own track',
    tlAddVid: 'Add another video clip to the timeline',
    mAdd: 'Add another song to the timeline',
    mTrim: 'Trim the selected song at the playhead',
    mReset: 'Restore the full song duration',
    imgAdd: 'Add images to the timeline',
    adjAdd: 'Add a picture adjustment to the timeline',
    slAdd: 'Add a slow-motion section at the playhead',
    slDel: 'Remove the selected slow-motion section',
    zOut: 'Zoom out of the timeline',
    zIn: 'Zoom into the timeline',
    zFit: 'Fit the whole edit in the timeline',
    tlUndo: 'Undo the last edit (Ctrl+Z)',
    tlRedo: 'Redo the last undone edit (Ctrl+Shift+Z)'
  };
  for (const [id, label] of Object.entries(labels)) {
    const el = document.getElementById(id);
    if (!el) continue;
    if (!el.title) el.title = label;
    if (!el.hasAttribute('aria-label')) el.setAttribute('aria-label', el.title || label);
  }
  document.querySelectorAll('button[title]').forEach((el) => {
    if (!el.hasAttribute('aria-label')) el.setAttribute('aria-label', el.title);
  });
})();
</script>
<script>
/* STUDIO V11 — command menu and canvas focus enhancements; existing handlers retained. */
(() => {
  'use strict';
  const el = (id) => document.getElementById(id);
  const modal = el('commandPalette');
  const input = el('commandInput');
  const results = el('commandResults');
  const trigger = el('paletteLaunch');
  const focusButton = el('focusPreview');
  if (!modal || !input || !results || !trigger || !focusButton) return;
  const commands = [
    { name:'Open video', description:'Import footage for the canvas', icon:'▣', group:'Media', id:'vidBtn', terms:'import footage file' },
    { name:'Add video clip', description:'Insert another clip in the timeline', icon:'＋', group:'Media', id:'vidAddBtn', terms:'import media' },
    { name:'Add audio', description:'Add a song or audio track', icon:'♫', group:'Media', id:'musBtn', terms:'song music import' },
    { name:'Media panel', description:'Import and manage assets', icon:'▣', group:'Workspace', tab:'media', terms:'video source' },
    { name:'Lyrics panel', description:'Edit words and timings', icon:'≡', group:'Workspace', tab:'lyrics', terms:'subtitle text captions' },
    { name:'Style panel', description:'Typography and lyric presets', icon:'Aa', group:'Workspace', tab:'style', terms:'font design caption' },
    { name:'Video effects panel', description:'Color grading and motion', icon:'✧', group:'Workspace', tab:'video', terms:'fx blur glow color' },
    { name:'Overlays panel', description:'Images and visual layers', icon:'▧', group:'Workspace', tab:'image', terms:'graphics png' },
    { name:'Animate panel', description:'Edit keyframes and movement', icon:'◇', group:'Workspace', tab:'anim', terms:'motion' },
    { name:'Export panel', description:'Configure the final render', icon:'↗', group:'Workspace', tab:'export', terms:'save file video' },
    { name:'Save or open projects', description:'Manage project files', icon:'▤', group:'Project', id:'projBtn', terms:'library backup open save' },
    { name:'Create new project', description:'Start a blank named project', icon:'＋', group:'Project', id:'pjNew', terms:'new blank create project' },
    { name:'Project checklist', description:'Track editing workflow for this project', icon:'☑', group:'Project', id:'workflowBtn', terms:'work steps before editing finish' },
    { name:'Show Medal clips', description:'Browse your game recordings', icon:'▦', group:'Project', id:'libHandle', terms:'library' },
    { name:'Undo edit', description:'Restore the previous state', icon:'↶', group:'Edit', id:'tlUndo', terms:'history' },
    { name:'Redo edit', description:'Reapply the last change', icon:'↷', group:'Edit', id:'tlRedo', terms:'history' },
    { name:'Split at playhead', description:'Cut the active video clip', icon:'✂', group:'Edit', id:'tlSplit', terms:'blade cut timeline' },
    { name:'Toggle end video at audio', description:'Preview and export end at the last music track', icon:'♫', group:'Edit', id:'endAtAudio' },
    { name:'Auto-find highlights', description:'Set the clip scope and sensitivity', icon:'◇', group:'Edit', id:'hlFind' },
    { name:'Review highlights', description:'Jump to scored moments and choose what to keep', icon:'◇', group:'Edit', id:'hlReview' },
    { name:'Cut to highlights', description:'Keep the time around approved highlights', icon:'✂', group:'Edit', id:'hlCut' },
    { name:'Fit timeline', description:'Show the whole edit in the timeline', icon:'⤢', group:'Edit', id:'zFit', terms:'zoom' },
    { name:'Add lyric line', description:'Insert a line at the playhead', icon:'+', group:'Edit', id:'addLine', terms:'caption subtitle' },
    { name:'Preview export', description:'Render and review the final MP4 with the current export settings', icon:'▷', group:'Export', id:'renderPreview' },
    { name:'Focus preview', description:'Toggle distraction-free canvas', icon:'⛶', group:'View', id:'focusPreview', terms:'fullscreen workspace' },
    { name:'Toggle inspector', description:'Show or hide the side panel', icon:'▥', group:'View', id:'showR', terms:'sidebar settings' },
    { name:'Keyboard shortcuts', description:'See all editor key commands', icon:'?', group:'View', id:'kbHelp', terms:'help keys' },
    { name:'Export video', description:'Jump to final render settings', icon:'↑', group:'Export', id:'goExport', terms:'output mp4 render' }
  ];
  let shown = [];
  let index = 0;
  let previousFocus = null;
  const isEditable = (target) => !!(target && (target.closest('input,textarea,select,[contenteditable="true"]')));
  const available = c => {
    if (c.tab) return !!document.querySelector('#ltabs [data-t="'+c.tab+'"]');
    return !!(el(c.id) && !el(c.id).disabled);
  };
  function render() {
    const term = input.value.trim().toLocaleLowerCase();
    const tokens = term.split(/\s+/).filter(Boolean);
    shown = commands.filter(c => {
      const hay = (c.name+' '+c.description+' '+c.group+' '+(c.terms||'')).toLocaleLowerCase();
      return tokens.every(t => hay.includes(t));
    });
    index = Math.max(0,Math.min(index,shown.length-1));
    results.replaceChildren();
    if (!shown.length) {
      const empty = document.createElement('div'); empty.className='command-empty';
      empty.textContent='No actions found. Try “lyrics”, “split”, or “export”.';
      results.appendChild(empty); return;
    }
    let previousGroup='';
    shown.forEach((c,i) => {
      if (!term && c.group !== previousGroup) {
        const heading=document.createElement('div');heading.className='command-title';
        heading.textContent=c.group;results.appendChild(heading);
        previousGroup=c.group;
      }
      const button=document.createElement('button');button.type='button';
      button.className='command-item'+(i===index?' active':'');
      button.setAttribute('role','option');button.setAttribute('aria-selected',String(i===index));
      button.disabled=!available(c);
      const ico=document.createElement('span');ico.className='command-ico';ico.textContent=c.icon;
      const copy=document.createElement('span');copy.className='command-copy';
      const bold=document.createElement('b');bold.textContent=c.name;
      const small=document.createElement('small');small.textContent=c.description;
      copy.append(bold,small);
      const arrow=document.createElement('span');arrow.className='command-arrow';arrow.textContent='↗';
      button.append(ico,copy,arrow);
      button.addEventListener('mouseenter',()=>{index=i;updateActive()});
      button.addEventListener('click',()=>run(i));
      results.appendChild(button);
    });
  }
  function updateActive(){
    const rows=results.querySelectorAll('.command-item');
    rows.forEach((r,i)=>{r.classList.toggle('active',i===index);r.setAttribute('aria-selected',String(i===index))});
    if (rows[index]) rows[index].scrollIntoView({block:'nearest'});
  }
  function open() {
    if (!modal.hidden) return;
    previousFocus=document.activeElement;
    modal.hidden=false; input.value='';index=0;render();
    input.focus({preventScroll:true});
  }
  function close() {
    if (modal.hidden) return;
    modal.hidden=true;
    if (previousFocus && typeof previousFocus.focus==='function') previousFocus.focus({preventScroll:true});
  }
  function run(i) {
    const c=shown[i]; if (!c || !available(c)) return;
    close();
    // Commands that open an inspector panel must also reveal it from focus mode.
    if ((c.tab || c.id==='goExport') && document.body.classList.contains('focus-editor')) toggleFocus(false);
    const target=c.tab ? document.querySelector('#ltabs [data-t="'+c.tab+'"]') : el(c.id);
    if (target) target.click();
  }
  trigger.addEventListener('click', open);
  modal.addEventListener('pointerdown', e=>{if(e.target===modal) close()});
  input.addEventListener('input',()=>{index=0;render()});
  input.addEventListener('keydown',e=>{
    if(e.key==='ArrowDown'){e.preventDefault();e.stopPropagation();if(shown.length){index=(index+1)%shown.length;updateActive()}}
    else if(e.key==='ArrowUp'){e.preventDefault();e.stopPropagation();if(shown.length){index=(index-1+shown.length)%shown.length;updateActive()}}
    else if(e.key==='Enter'){e.preventDefault();e.stopPropagation();run(index)}
  });
  function toggleFocus(force) {
    const on=typeof force==='boolean' ? force : !document.body.classList.contains('focus-editor');
    document.body.classList.toggle('focus-editor',on);
    focusButton.setAttribute('aria-pressed',String(on));
    focusButton.querySelector('.focus-label').textContent=on?'Exit focus':'Focus';
    focusButton.title=on?'Exit focus mode (Alt+P)':'Focus on the preview (Alt+P)';
    requestAnimationFrame(()=>window.dispatchEvent(new Event('resize')));
  }
  focusButton.addEventListener('click',()=>toggleFocus());
  // The primary Export button is always usable, even in distraction-free mode.
  el('goExport').addEventListener('click',()=>{if(document.body.classList.contains('focus-editor'))toggleFocus(false)},true);
  document.addEventListener('keydown',e=>{
    if ((e.ctrlKey || e.metaKey) && !e.shiftKey && e.key.toLowerCase()==='k') {
      e.preventDefault();e.stopImmediatePropagation();modal.hidden?open():close();return;
    }
    if (!modal.hidden) {
      if(e.key==='Escape'){e.preventDefault();e.stopImmediatePropagation();close()}
      return;
    }
    if (e.altKey && !e.ctrlKey && !e.metaKey && e.code==='KeyP') {
      e.preventDefault();e.stopImmediatePropagation();toggleFocus();return;
    }
    if(e.key==='Escape' && document.body.classList.contains('focus-editor') && !isEditable(e.target)){
      e.preventDefault();e.stopImmediatePropagation();toggleFocus(false);
    }
  },true);
})();
/* Create cube particles once. CSS handles the hover loop and stops it on exit. */
(()=>{
 document.querySelectorAll('#ltabs button[data-t]').forEach(button=>{
  if(button.querySelector('.nav-cube-trail'))return;
  const trail=document.createElement('span');
  trail.className='nav-cube-trail';trail.setAttribute('aria-hidden','true');
  for(let i=0;i<13;i++){
   const cube=document.createElement('i');
   cube.style.setProperty('--cube-y',(17+(i*19)%66)+'%');
   cube.style.setProperty('--cube-size',(3+(i%3)*1.3)+'px');
   cube.style.setProperty('--cube-dy',((i%4)-1.5)*7+'px');
   cube.style.setProperty('--cube-speed',(2+(i%4)*.15)+'s');
   cube.style.setProperty('--cube-delay',(-i*.16)+'s');
   cube.style.setProperty('--cube-opacity',(.30+(i%4)*.055).toFixed(2));
   trail.appendChild(cube);
  }
  button.appendChild(trail);
 });
})();
/* Sl-Envy v2.0.6: the enlarged original swarm remains in orbit. Only cursor-
   struck particles scatter; impulse scales with measured cursor speed. They
   coast for several seconds and return slowly without an orb-edge cutoff. */
(()=>{
 const empty=document.getElementById('empty'),canvas=document.getElementById('nanobotSphere'),slot=empty?.querySelector('.nanobot-slot');
 if(!empty||!canvas||!slot)return;
 const ctx=canvas.getContext('2d',{alpha:true,desynchronized:true});
 if(!ctx)return;
 const reduced=matchMedia('(prefers-reduced-motion:reduce)');
 const COUNT=1050,GOLDEN=Math.PI*(3-Math.sqrt(5)),TAU=Math.PI*2;
 const particles=new Array(COUNT);
 const projected=Array.from({length:COUNT},()=>({}));
 for(let i=0;i<COUNT;i++){
  const y=1-2*(i+.5)/COUNT,rr=Math.sqrt(Math.max(0,1-y*y));
  const phase=((Math.imul(i+1,2654435761)>>>0)/4294967296)*TAU;
  const a=i*GOLDEN;
  particles[i]={x:rr*Math.cos(a),y,z:rr*Math.sin(a),phase,
   speed:.24+(i%13)*.014,orbit:.12+(i%9)*.016,
   r:.94+(i%19)*.008,size:.64+(i%11)*.063,stream:(i%5)/5,
   // Mode 0 = untouched and using ONLY the original orbit.
   // Mode 1 = zero-gravity flight; mode 2 = gentle, constant-speed homeward drift.
   ox:0,oy:0,vx:0,vy:0,mode:0,age:0,flight:0,hitCooldown:0};
 }
 let raf=0,w=0,h=0,lastTime=0,hasMotion=false;
 const mouse={x:0,y:0,active:false,lastStamp:0,speed:0};
 const swipes=[]; // Sweep all queued cursor segments to catch fast mouse passes.
 let dragStart=null,suppressDragClick=false;
 function pointerPosition(event){
  const box=canvas.getBoundingClientRect();
  return {x:event.clientX-box.left,y:event.clientY-box.top};
 }
 empty.addEventListener('pointermove',event=>{
  if(event.pointerType==='touch'||empty.hidden)return;
  const pos=pointerPosition(event),stamp=event.timeStamp||performance.now();
  if(mouse.active){
   const dx=pos.x-mouse.x,dy=pos.y-mouse.y;
   const length=Math.hypot(dx,dy);
   if(length>.5){
    // Measure true pointer travel (pixels/second) instead of treating every
    // tiny mousemove as a full-strength swipe. A short low-pass filter removes
    // spikes from high-polling-rate mice and uneven browser event delivery.
    const elapsed=Math.max(4,Math.min(500,stamp-mouse.lastStamp||16.667));
    const instantaneous=length*1000/elapsed;
    const response=1-Math.exp(-elapsed/45);
    mouse.speed+=(instantaneous-mouse.speed)*response;
    // Below ~180 px/s, hovering and tiny adjustments should not scatter dots.
    // Medium swipes yield small impulses; fast swipes launch them farther.
    const normalized=Math.max(0,Math.min(1,(mouse.speed-180)/1320));
    const strength=Math.pow(normalized,1.3);
    if(strength>.012){
     swipes.push({ax:mouse.x,ay:mouse.y,bx:pos.x,by:pos.y,
                  ux:dx/length,uy:dy/length,length,strength});
     if(swipes.length>14)swipes.shift();
    }
   }
  }
  mouse.x=pos.x;mouse.y=pos.y;mouse.lastStamp=stamp;mouse.active=true;
  if(dragStart&&event.pointerId===dragStart.id&&
     Math.hypot(event.clientX-dragStart.x,event.clientY-dragStart.y)>8){
   dragStart.moved=true;
  }
  // A swipe still works when Lite Mode has paused automatic ambient movement.
  if(swipes.length&&!raf&&allowed())raf=requestAnimationFrame(tick);
 },{passive:true});
 empty.addEventListener('pointerdown',event=>{
  if(event.pointerType==='touch'||event.button!==0)return;
  dragStart={id:event.pointerId,x:event.clientX,y:event.clientY,moved:false};
  suppressDragClick=false;
 },{passive:true});
 empty.addEventListener('pointerup',event=>{
  if(dragStart&&event.pointerId===dragStart.id){
   suppressDragClick=dragStart.moved;
   dragStart=null;
  }
 },{passive:true});
 empty.addEventListener('click',event=>{
  // Swiping across the dots must not open the video picker accidentally.
  if(suppressDragClick){suppressDragClick=false;event.preventDefault();event.stopImmediatePropagation()}
 },true);
 const clearPointer=()=>{mouse.active=false;mouse.lastStamp=0;mouse.speed=0;dragStart=null};
 empty.addEventListener('pointerleave',clearPointer);
 empty.addEventListener('pointercancel',clearPointer);
 function size(){
  const box=canvas.getBoundingClientRect();
  if(!box.width||!box.height)return false;
  const ratio=Math.max(.5,Math.min(window.devicePixelRatio||1,1.6,1280/box.width,760/box.height));
  const bw=Math.max(1,Math.round(box.width*ratio)),bh=Math.max(1,Math.round(box.height*ratio));
  if(canvas.width!==bw||canvas.height!==bh){canvas.width=bw;canvas.height=bh}
  w=box.width;h=box.height;ctx.setTransform(ratio,0,0,ratio,0,0);
  return true;
 }
 function render(ms){
  if(!size())return;
  const t=still()?0:ms*.001;
  const dt=lastTime?Math.max(0,Math.min(3,(ms-lastTime)/16.667)):1;
  lastTime=ms;
  ctx.clearRect(0,0,w,h);
  // Compute the orb's home center using its original layout row, but draw on
  // the entire preview canvas so ejected particles are not clipped at that row.
  const bounds=canvas.getBoundingClientRect(),home=slot.getBoundingClientRect();
  const centerX=home.left-bounds.left+home.width*.5;
  const centerY=home.top-bounds.top+home.height*.52;
  const radius=Math.min(home.width*.135,home.height*.32,78)*1.05*1.20; // preserve 2.0.4's 20% larger orb
  if(radius<2)return;
  const spin=-t*.24,sinY=Math.sin(spin),cosY=Math.cos(spin);
  const pitch=-1.1+.07*Math.sin(t*.72),sinX=Math.sin(pitch),cosX=Math.cos(pitch);
  const roll=.21*Math.sin(t*.42),sinZ=Math.sin(roll),cosZ=Math.cos(roll);
  const contactRadius=Math.max(15,Math.min(radius*.38,32));
  const pts=projected;
  let moving=0;
  for(let i=0;i<COUNT;i++){
   const p=particles[i];
   if(p.hitCooldown>0)p.hitCooldown=Math.max(0,p.hitCooldown-dt);
   // Nearby orbits shear past one another and move independently in depth.
   const swirl=-t*(p.speed*1.35)+.12*Math.sin(t*.46+p.phase);
   const ca=Math.cos(swirl),sa=Math.sin(swirl);
   const ox=p.x*ca-p.z*sa,oz=p.x*sa+p.z*ca;
   const lat=p.y+Math.sin(t*(1.1+p.stream*.45)+p.phase)*.085*(1-Math.abs(p.y));
   const drift=Math.sin(t*(1.45+p.stream*.55)+p.phase*1.35)*.026;
   const x=ox*(p.r+drift),y=lat*(p.r+drift),z=oz*(p.r+drift);
   const y1=y*cosX-z*sinX,z1=y*sinX+z*cosX;
   const x2=x*cosY-z1*sinY,z2=x*sinY+z1*cosY;
   const x3=x2*cosZ-y1*sinZ,y3=x2*sinZ+y1*cosZ;
   const depth=(z2+1)*.5,perspective=1+.16*z2;
   // Individual zero-gravity micro-currents make the orb feel alive without
   // moving its shape or changing which particles respond to the mouse.
   const air=.010*radius*(1-Math.abs(p.y)*.4);
   const baseX=centerX+x3*radius*perspective+Math.sin(t*.31+p.phase*8.1+i*.02)*air,
         baseY=centerY+y3*radius*perspective+Math.cos(t*.28+p.phase*6.7+i*.017)*air;

   if(swipes.length&&p.hitCooldown<=0){
    // Check the swept line segment, so a quick cursor pass catches particles
    // between pointer events. ONLY nearby particles receive an impulse.
    let best=0,hit=null,normalX=0,normalY=0;
    for(let j=0;j<swipes.length;j++){
     const s=swipes[j];
     const proj=Math.max(0,Math.min(s.length,
                      (baseX+p.ox-s.ax)*s.ux+(baseY+p.oy-s.ay)*s.uy));
     const nx=baseX+p.ox-(s.ax+s.ux*proj);
     const ny=baseY+p.oy-(s.ay+s.uy*proj);
     const distance=Math.hypot(nx,ny);
     if(distance>=contactRadius)continue;
     const falloff=Math.pow(1-distance/contactRadius,1.25);
     const impact=falloff*s.strength;
     if(impact>best){best=impact;hit=s;normalX=nx;normalY=ny}
    }
    if(hit&&best>.01){
     const distance=Math.hypot(normalX,normalY);
     const side=distance>.001?1/distance:0;
     const nx=side?normalX*side:-hit.uy;
     const ny=side?normalY*side:hit.ux;
     const angle=p.phase*9.73+i*.021;
     const dirX=hit.ux*.75+nx*.52+Math.sin(angle)*.13;
     const dirY=hit.uy*.75+ny*.52+Math.cos(angle)*.13;
     const magnitude=Math.max(.001,Math.hypot(dirX,dirY));
     // Launch strength comes from ACTUAL cursor speed, not a fixed kick.
     // Nearby slow movements produce almost no drift; a fast sweep sends
     // only the touched dots farther across the available black space.
     const launch=Math.min(1.3,1.32*best);
     p.vx=Math.max(-1.45,Math.min(1.45,p.vx*.18+dirX/magnitude*launch));
     p.vy=Math.max(-1.45,Math.min(1.45,p.vy*.18+dirY/magnitude*launch));
     p.mode=1;p.age=0;
     // Prevent hundreds of tiny mousemove events from stacking new launches
     // and restarting the flight timer every frame while hovering.
     p.hitCooldown=18;
     // Keep the existing several-second free drift and slow reunion.
     p.flight=160+hit.strength*36+(i%7)*2;
    }
   }
   if(p.mode){
    p.age+=dt;
    if(p.age<p.flight){
     // Weightless flight: tiny independent steering, with no instant snap-back.
     const driftT=t*(.45+(i%5)*.052)+p.phase*5.1;
     p.vx+=Math.sin(driftT)*.004*dt;
     p.vy+=Math.cos(driftT*.87)*.004*dt;
     // Very low drag: the lower initial speed now carries dots farther over time.
     const drag=Math.pow(.9972,dt);
     p.vx*=drag;p.vy*=drag;
    }else{
     p.mode=2;
     // A gentle homing velocity, not a stronger and stronger attraction.
     // The particle turns around gradually, then approaches the moving orbit
     // at no more than 0.68 px per 60-Hz frame (easing down near home).
     const distance=Math.hypot(p.ox,p.oy);
     const returnSpeed=Math.min(.68,distance*.012);
     const desiredX=distance>0?-p.ox/distance*returnSpeed:0;
     const desiredY=distance>0?-p.oy/distance*returnSpeed:0;
     const blend=1-Math.pow(.954,dt);
     p.vx+=(desiredX-p.vx)*blend;
     p.vy+=(desiredY-p.vy)*blend;
    }
    p.ox+=p.vx*dt;p.oy+=p.vy*dt;
    // No arbitrary offset clamp: the whole preview is now drawable space.
    // Nanobots are allowed to coast beyond the orb and quietly return.
    if(p.mode===2&&p.age>p.flight+60&&
       Math.hypot(p.ox,p.oy)<.55&&
       Math.hypot(p.vx,p.vy)<.045){
     p.ox=0;p.oy=0;p.vx=0;p.vy=0;p.mode=0;p.age=0;
    }else{moving++}
   }
   // Fade near the OUTER preview boundary, not an invisible square around
   // the swarm. This hides the natural viewport edge without stopping movement.
   const px=baseX+p.ox,py=baseY+p.oy;
   const margin=Math.max(14,Math.min(32,w*.07,h*.09));
   const edge=Math.min(px,py,w-px,h-py);
   const edgeFade=Math.max(0,Math.min(1,edge/margin));
   const dot=pts[i];
   dot.x=px;dot.y=py;dot.trailX=p.prevX;dot.trailY=p.prevY;dot.scattered=!!p.mode;
   dot.z=z2;dot.depth=depth;
   dot.r=p.size*(.71+depth*.42)*(1+.055*Math.sin(t*.68+p.phase*4));
   dot.alpha=(.14+depth*.39)*(.85+.15*Math.sin(t*2+p.phase*5.4))*edgeFade;
   p.prevX=px;p.prevY=py;
  }
  swipes.length=0;hasMotion=moving>0;
  pts.sort((a,b)=>a.z-b.z);
  for(let i=0;i<pts.length;i++){
   const p=pts[i];
   if(p.alpha<=.001)continue;
   if(p.scattered&&Number.isFinite(p.trailX)&&Number.isFinite(p.trailY)){
    const step=Math.hypot(p.x-p.trailX,p.y-p.trailY);
    if(step>1.1&&step<19){
     ctx.strokeStyle='rgba(213,205,255,'+(p.alpha*.14).toFixed(3)+')';
     ctx.lineWidth=Math.max(.45,p.r*.55);ctx.lineCap='round';
     ctx.beginPath();ctx.moveTo(p.trailX,p.trailY);ctx.lineTo(p.x,p.y);ctx.stroke();
    }
   }
   if(p.depth>.78&&i%29===0){
    ctx.fillStyle='rgba(255,255,255,'+(p.alpha*.07)+')';
    ctx.beginPath();ctx.arc(p.x,p.y,p.r*2.1,0,TAU);ctx.fill();
   }
   ctx.fillStyle='rgba(255,255,255,'+p.alpha+')';
   ctx.beginPath();ctx.arc(p.x,p.y,p.r,0,TAU);ctx.fill();
  }
 }
 const allowed=()=>!empty.hidden&&!document.hidden;
 const still=()=>reduced.matches||liteActive('ambient');
 function tick(ms){
  raf=0;if(!allowed())return;
  render(ms);
  if(!still()||hasMotion||swipes.length)raf=requestAnimationFrame(tick);
 }
 function update(){
  if(raf)cancelAnimationFrame(raf);raf=0;lastTime=0;
  if(!allowed()){
   clearPointer();swipes.length=0;
   // A later return to an empty preview starts with its normal assembled sphere.
   for(const p of particles){p.ox=0;p.oy=0;p.vx=0;p.vy=0;p.mode=0;p.age=0;p.hitCooldown=0;p.prevX=null;p.prevY=null}
   return;
  }
  if(still()){render(0);return}
  raf=requestAnimationFrame(tick);
 }
 new MutationObserver(update).observe(empty,{attributes:true,attributeFilter:['hidden']});
 document.addEventListener('visibilitychange',update);
 window.addEventListener('resize',()=>{clearPointer();update()},{passive:true});
 reduced.addEventListener?.('change',update);
 window.addEventListener('sl-lite-change',update);
 update();
})();
/* Fast startup terminal. Visual only, never delays rendering or input. */
(()=>{
 const screen=document.getElementById('bootScreen'),lines=document.getElementById('bootLines');
 if(!screen||!lines)return;
 const reduce=matchMedia('(prefers-reduced-motion:reduce)').matches;
 const dismiss=()=>{screen.classList.add('boot-done');setTimeout(()=>screen.remove(),500)};
 if(reduce){setTimeout(dismiss,700);return}
 const log=[
  'boot sequence .............. START',
  'window host ................ OK',
  'project cache .............. READY',
  'preview renderer ........... ONLINE',
  'timeline / audio ........... READY',
  'background spectrum ........ ARMED',
  'workspace layout ........... READY',
  'session ready'
 ];
 let idx=0;
 const write=()=>{
  if(idx>=log.length){setTimeout(dismiss,800);return}
  const el=document.createElement('div');el.className='boot-line'+(idx===log.length-1?' good':'');
  el.textContent=log[idx++];lines.appendChild(el);
  lines.scrollTop=lines.scrollHeight;
  setTimeout(write,idx===log.length?280:170);
 };
 setTimeout(write,140);
 setTimeout(dismiss,3800);
})();
</script>
</body></html>"""


def _hwnd():
    """The Win32 handle of the borderless window (0 if it cannot be found)."""
    if WINDOW.get("hwnd"):
        return WINDOW["hwnd"]
    h = 0
    try:
        h = int(WINDOW["w"].native.Handle.ToInt64())
    except Exception:
        h = 0
    if not h and os.name == "nt":
        try:
            import ctypes
            h = int(ctypes.windll.user32.FindWindowW(None, APP_TITLE) or 0)
        except Exception:
            h = 0
    WINDOW["hwnd"] = h
    return h


def _win_scale(hwnd):
    """Screen pixels per CSS pixel (display scaling), e.g. 1.25 at 125 %."""
    try:
        import ctypes
        d = ctypes.windll.user32.GetDpiForWindow(hwnd)
        if d:
            return d / 96.0
    except Exception:
        pass
    return 1.0


def _win_rect(hwnd):
    import ctypes
    from ctypes import wintypes
    r = wintypes.RECT()
    ctypes.windll.user32.GetWindowRect(hwnd, ctypes.byref(r))
    return [r.left, r.top, r.right, r.bottom]


def _win_place(hwnd, l, t, r, b, topmost=None):
    import ctypes
    flags = 0x0010 | (0x0004 if topmost is None else 0)    # SWP_NOACTIVATE | SWP_NOZORDER
    after = {None: 0, True: -1, False: -2}[topmost]          # HWND_TOPMOST / HWND_NOTOPMOST
    ctypes.windll.user32.SetWindowPos(ctypes.c_void_p(hwnd), ctypes.c_void_p(after), int(l), int(t),
                                      int(r - l), int(b - t), flags)


class _WinApi:
    """Native window actions, with legacy frameless helpers if enabled."""

    def is_frameless(self):
        return bool(WINDOW.get("frameless"))

    def minimize(self):
        WINDOW["w"].minimize()

    def _zoomed(self):
        try:
            import ctypes
            return bool(ctypes.windll.user32.IsZoomed(ctypes.c_void_p(_hwnd())))
        except Exception:
            return WINDOW["max"]

    def toggle_max(self):
        """Maximize / restore. Returns True when the window is now maximized."""
        w = WINDOW["w"]
        if WINDOW["fs"]:
            self.set_fullscreen(False)
        if self._zoomed():
            w.restore()
            WINDOW["max"] = False
        else:
            try:   # keep the taskbar visible: a borderless window would otherwise cover the whole screen
                from System.Windows.Forms import Screen
                f = w.native
                f.MaximizedBounds = Screen.FromControl(f).WorkingArea
            except Exception:
                pass
            w.maximize()
            WINDOW["max"] = True
        return WINDOW["max"]

    def begin_resize(self, edge):
        """Remember the window rectangle at the start of an edge drag."""
        if os.name != "nt" or WINDOW["fs"] or self._zoomed():
            return False
        try:
            hw = _hwnd()
            WINDOW["rect"] = (_win_rect(hw), edge)
            return True
        except Exception:
            return False

    def resize_to(self, dx, dy):
        """Resize by the mouse distance (in CSS pixels) moved since begin_resize."""
        try:
            hw = _hwnd()
            (l, t, r, b), edge = WINDOW["rect"]
            sc = _win_scale(hw)
            dx, dy = int(float(dx) * sc), int(float(dy) * sc)
            mw, mh = int(900 * sc), int(600 * sc)
            if "e" in edge:
                r = max(r + dx, l + mw)
            if "w" in edge:
                l = min(l + dx, r - mw)
            if "s" in edge:
                b = max(b + dy, t + mh)
            if "n" in edge:
                t = min(t + dy, b - mh)
            _win_place(hw, l, t, r, b)
        except Exception:
            pass
        return True

    def set_fullscreen(self, on):
        """Make the window cover the whole screen (taskbar too), or put it back."""
        on = bool(on)
        if on == WINDOW["fs"]:
            return on
        w = WINDOW["w"]
        try:
            import ctypes
            from ctypes import wintypes
            hw = _hwnd()
            u = ctypes.windll.user32
            if on:
                was_max = self._zoomed()
                if was_max:
                    w.restore()
                    time.sleep(0.15)
                WINDOW["pre_fs"] = (_win_rect(hw), was_max)

                class _MI(ctypes.Structure):
                    _fields_ = [("cbSize", wintypes.DWORD), ("rcMonitor", wintypes.RECT),
                                ("rcWork", wintypes.RECT), ("dwFlags", wintypes.DWORD)]
                mi = _MI()
                mi.cbSize = ctypes.sizeof(_MI)
                mon = u.MonitorFromWindow(ctypes.c_void_p(hw), 2)    # nearest monitor
                u.GetMonitorInfoW(ctypes.c_void_p(mon), ctypes.byref(mi))
                m = mi.rcMonitor
                _win_place(hw, m.left, m.top, m.right, m.bottom, topmost=True)
                WINDOW["fs"] = True
            else:
                rect, was_max = WINDOW["pre_fs"] or (None, False)
                WINDOW["fs"] = False
                if rect:
                    _win_place(hw, *rect, topmost=False)
                else:
                    _win_place(hw, 100, 100, 1380, 1000, topmost=False)
                if was_max:
                    w.maximize()
                    WINDOW["max"] = True
        except Exception as e:
            print("Fullscreen failed:", e)
        return WINDOW["fs"]

    def close_app(self):
        threading.Thread(target=lambda: _stop_server("window closed"), daemon=True).start()


def _app_icon():
    """Use the embedded brand mark for native windows, including updated EXEs."""
    import base64
    try:
        data = base64.b64decode(APP_ICON_ICO)
        path = _cache_dir("ui") / "Sl-Envy.ico"
        if not path.exists() or path.read_bytes() != data:
            path.write_bytes(data)
        return str(path)
    except OSError as exc:
        print("Could not cache window icon:", exc)
        return None


def _style_native_titlebar():
    """Tint the Windows native caption to match the dark workspace."""
    if os.name != "nt" or WINDOW.get("frameless"):
        return
    try:
        import ctypes
        from ctypes import wintypes
        hwnd = _hwnd()
        if not hwnd:
            return
        dwm = ctypes.WinDLL("dwmapi")
        set_attr = dwm.DwmSetWindowAttribute
        set_attr.argtypes = [wintypes.HWND, wintypes.DWORD, ctypes.c_void_p, wintypes.DWORD]
        set_attr.restype = ctypes.c_long
        def colorref(r, g, b):
            return r | (g << 8) | (b << 16)
        def apply(attr, value):
            data = ctypes.c_int(value)
            return set_attr(hwnd, attr, ctypes.byref(data), ctypes.sizeof(data))
        apply(20, 1)  # dark caption buttons
        apply(35, colorref(12, 12, 15))  # dark navy-purple caption
        apply(36, colorref(218, 212, 237))  # pale lavender title
        apply(34, colorref(48, 48, 55))  # muted purple border
    except Exception as exc:
        print("Native title bar color unavailable:", exc)


def _update_window_icon():
    """Apply the modern ICO to the actual native HWND, not only the HTML favicon.

    Existing EXE/shortcut icons are Windows resources; those require rebuilding
    the EXE with Sl-Envy.ico, but this updates the running window/taskbar icon.
    """
    if os.name != "nt":
        return
    try:
        import ctypes
        from ctypes import wintypes
        hwnd = _hwnd()
        if not hwnd:
            return
        user32 = ctypes.windll.user32
        user32.LoadImageW.argtypes = [wintypes.HINSTANCE, wintypes.LPCWSTR,
                                     wintypes.UINT, ctypes.c_int, ctypes.c_int, wintypes.UINT]
        user32.LoadImageW.restype = wintypes.HANDLE
        user32.SendMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
        user32.SendMessageW.restype = wintypes.LPARAM
        icon_path = _app_icon()
        if not icon_path:
            return
        # LR_LOADFROMFILE=0x10, IMAGE_ICON=1; native size picks suitable ICO entry.
        for which, px in ((0, 16), (1, 48)):
            hicon = user32.LoadImageW(None, icon_path, 1, px, px, 0x10)
            if hicon:
                user32.SendMessageW(hwnd, 0x0080, which, int(hicon))
    except Exception as exc:
        print("Native icon update unavailable:", str(exc)[:200])


def run_desktop_window(url, frameless=False):
    """Launch in a native, opaque Windows window by default for snap layouts,
    cross-monitor movement, native DPI handling and standard title-bar controls.
    The optional legacy frameless mode remains available via --frameless."""
    try:
        import webview
    except Exception:
        return False
    try:
        webview.settings["ALLOW_DOWNLOADS"] = True
        webview.settings["DRAG_REGION_DIRECT_TARGET_ONLY"] = True
    except Exception:
        pass
    WINDOW["frameless"] = bool(frameless)
    kw = dict(js_api=_WinApi(), width=1280, height=900, min_size=(900, 600), frameless=bool(frameless),
              easy_drag=False, shadow=bool(frameless), text_select=True)
    win = None
    for _ in range(8):
        try:
            win = webview.create_window(APP_TITLE, url, **kw)
            break
        except TypeError as e:   # this pywebview version does not know one of the options: drop it
            m = re.search(r"'(\w+)'", str(e))
            if m and m.group(1) in kw and m.group(1) not in ("frameless", "js_api"):
                kw.pop(m.group(1))
            else:
                return False
        except Exception:
            return False
    if win is None:
        return False
    WINDOW["w"] = win
    if not frameless:
        win.events.shown += _style_native_titlebar
    win.events.shown += _update_window_icon
    try:
        store = OUT_DIR / "webview"      # keeps the page's saved settings between runs
        store.mkdir(exist_ok=True)
        webview.start(gui="edgechromium", private_mode=False, storage_path=str(store), icon=_app_icon())
    except Exception as e:
        print("Could not open the desktop window:", e)
        WINDOW["w"] = None
        return False
    return True


def open_app_window(url):
    """Open the page as its own app-style window (Edge or Chrome, no tabs or
    address bar). Falls back to the normal browser."""
    if os.name == "nt":
        exes = []
        for env in ("ProgramFiles(x86)", "ProgramFiles", "LocalAppData"):
            base = os.environ.get(env)
            if base:
                exes.append(Path(base) / "Microsoft" / "Edge" / "Application" / "msedge.exe")
                exes.append(Path(base) / "Google" / "Chrome" / "Application" / "chrome.exe")
        for exe in exes:
            if exe.exists():
                try:
                    subprocess.Popen([str(exe), f"--app={url}", "--window-size=1280,900"])
                    return
                except OSError:
                    pass
    webbrowser.open(url)


def _studio_version_at(port):
    """Return None for other servers and an empty string for older Sl-Envy builds."""
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{port}/ping", timeout=1) as r:
            if r.read().decode("utf-8", "replace").strip() == "lyrics-studio":
                return r.headers.get("X-Lyrics-Studio-Version", "")
    except Exception:
        pass
    return None


def _watch_idle(server, mode):
    """Auto-shutdown.

    * Window mode: quit once the window has been closed (no heartbeat).
    * Every mode: quit after IDLE["limit"] seconds without activity. A running job
      (transcribe, export, upload, download) is never idle, and the clock restarts
      when it finishes.
    """
    while True:
        time.sleep(5)
        now = time.time()
        with _idle_lock:
            busy = IDLE["busy"] > 0 or PROG["on"]
            if busy:
                IDLE["last"] = now
        if busy:
            continue
        t = HEART["t"]
        if mode["hb"] and t and now - t > HEARTBEAT_TIMEOUT:
            _stop_server("the window was closed")
            return
        limit = IDLE["limit"]
        if limit and now - IDLE["last"] > limit:
            _stop_server(f"no activity for {limit / 60:g} minutes")
            return


def _idle_minutes(argv):
    """--idle-minutes=N / --no-idle / LYRICS_IDLE_MINUTES. Returns minutes (0 = never quit)."""
    if "--no-idle" in argv:
        return 0.0
    val = os.environ.get("LYRICS_IDLE_MINUTES")
    for a in argv:
        if a.startswith("--idle-minutes="):
            val = a.split("=", 1)[1]
    if val is None:
        return float(IDLE_MINUTES_DEFAULT)
    try:
        return max(0.0, float(val))
    except ValueError:
        print(f"Ignoring invalid idle timeout {val!r}; using {IDLE_MINUTES_DEFAULT} minutes.")
        return float(IDLE_MINUTES_DEFAULT)


def _listen_port(argv):
    value = next((arg.split("=", 1)[1] for arg in argv if arg.startswith("--port=")), str(PORT))
    try:
        port = int(value)
        if 0 <= port <= 65535:
            return port
    except ValueError:
        pass
    raise SystemExit("--port must be an integer from 0 to 65535 (0 chooses a free port).")


if __name__ == "__main__":
    first_port = _listen_port(sys.argv)
    if os.environ.pop("LYRICS_RESTARTED", None) and first_port:
        for _ in range(80):
            if _studio_version_at(first_port) is None:
                break
            time.sleep(0.25)
    server_only = "--server-only" in sys.argv
    window = not server_only and (
        "--window" in sys.argv
        or ("--browser" not in sys.argv and (getattr(sys, "frozen", False) or "--share" not in sys.argv)))
    share = "--share" in sys.argv
    IDLE["limit"] = int(_idle_minutes(sys.argv) * 60)
    IDLE["last"] = time.time()
    if share:
        SHARE.update(on=True, key=secrets.token_urlsafe(9))
    if sys.stdout is None:  # started with pythonw (no console): keep a log instead
        sys.stdout = sys.stderr = open(OUT_DIR / "app.log", "w", encoding="utf-8", buffering=1)
    opener = open_app_window if window else webbrowser.open

    # Reuse only a matching session. Two releases should not write to the same autosave.
    if not server_only and first_port:
        running = _studio_version_at(first_port)
        if running == APP_VERSION:
            opener(f"http://localhost:{first_port}")
            sys.exit(0)
        if running is not None:
            other = f"Sl-Envy {running}" if running else "An older build of Sl-Envy"
            message = (f"{other} is already running. Save any open work, close that window, "
                       f"then open {APP_TITLE} again.")
            print(message, file=sys.stderr)
            if window and os.name == "nt":
                import ctypes
                ctypes.windll.user32.MessageBoxW(None, message, APP_TITLE, 0x40)
            sys.exit(1)

    # If something else (e.g. an old copy) holds the port, use the next free one.
    server = None
    ports = range(first_port, min(first_port + 20, 65536)) if first_port else (0,)
    for port in ports:
        try:
            server = ThreadingHTTPServer(("0.0.0.0" if share else "127.0.0.1", port), Handler)
            break
        except OSError:
            print(f"Port {port} is already in use (an old copy may still be running), trying the next one...")
    if server is None:
        sys.exit("Could not find a free port. Close the other Sl-Envy window and try again.")
    port = server.server_port
    SERVER["s"] = server
    url = f"http://localhost:{port}"
    print(f"Sl-Envy running at {url}  (Ctrl+C to stop)")
    print(f"Output files are saved in {OUT_DIR}")
    if IDLE["limit"]:
        print(f"It quits by itself after {IDLE['limit'] / 60:g} minutes without activity "
              "(change: --idle-minutes=N, turn off: --no-idle).")
    if share:
        try:
            s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            s.connect(("10.255.255.255", 1))  # no packet is sent; just finds this PC's network address
            lan = s.getsockname()[0]
            s.close()
        except OSError:
            lan = "YOUR-PC-IP"
        print(f"\nSHARING ON. Your friend (same Wi-Fi/network) opens:\n  http://{lan}:{port}/?key={SHARE['key']}\n"
              "Only people with that full link can use it. Everyone shares one session, so take turns.")
    srv_thread = threading.Thread(target=server.serve_forever, daemon=True)
    srv_thread.start()
    threading.Thread(target=_prune_cache, daemon=True).start()
    desktop = window and not share
    legacy_frameless = "--frameless" in sys.argv and "--native-frame" not in sys.argv
    if window or IDLE["limit"]:
        # The pywebview window blocks until closed; no page heartbeat needed.
        watch = {"hb": window and not desktop}
        threading.Thread(target=_watch_idle, args=(server, watch), daemon=True).start()
    else:
        watch = {"hb": False}
    shown = False
    if desktop:
        shown = run_desktop_window(url, frameless=legacy_frameless)  # blocks until closed
        if shown:
            _stop_server("the window was closed")
    if not shown and not server_only:
        watch["hb"] = window              # normal app window: quit when it is closed
        threading.Timer(1.0, lambda: opener(url)).start()
    try:
        while srv_thread.is_alive():
            srv_thread.join(0.5)
    except KeyboardInterrupt:
        pass
    finally:
        try:
            server.server_close()
        except Exception:
            pass
