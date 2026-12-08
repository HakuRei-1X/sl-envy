"""FFmpeg smoke test for Rust render.rs audio topology, no Rust toolchain needed.

Run: python tests/ffmpeg_audio_smoke.py
Creates two short source clips (one silent) and checks that the preview WAV
and export audio stem follow the same trims, replacement song, and silence.
"""
import os
import shutil
import struct
import subprocess
import tempfile
import wave
from pathlib import Path

FFMPEG = shutil.which('ffmpeg')
if not FFMPEG:
    raise SystemExit('SKIP: ffmpeg not found')


def run(*args):
    subprocess.run([FFMPEG, '-hide_banner', '-loglevel', 'error', '-nostdin', '-y', *map(str, args)],
                   check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, timeout=90)


def read_samples(path):
    with wave.open(str(path), 'rb') as wav:
        assert wav.getframerate() == 48000 and wav.getnchannels() == 2
        data = wav.readframes(wav.getnframes())
    return [x / 32768 for x in struct.unpack('<' + 'h' * (len(data)//2), data)]


def same_length(a, b, tolerance=0.04):
    assert abs(len(a)-len(b)) <= int(48000*2*tolerance), (len(a), len(b))


def correlation(a, b):
    # AAC produces a tiny encoder delay and lossy differences. Compare the
    # audible segment; we are testing timeline alignment, not bit identity.
    if len(a) != len(b):
        n=min(len(a),len(b)); a=a[:n]; b=b[:n]
    dot=sum(x*y for x,y in zip(a[::8],b[::8]));
    x2=sum(x*x for x in a[::8]); y2=sum(y*y for y in b[::8]);
    return dot/((x2*y2)**0.5) if x2 and y2 else 0.0


with tempfile.TemporaryDirectory(prefix='sl_envy_native_audio_') as td:
    d=Path(td)
    clip0=d/'with_sound.mp4'; clip1=d/'silent.mp4'; song=d/'song.wav'
    run('-f','lavfi','-i','testsrc2=size=160x90:rate=30:duration=2',
        '-f','lavfi','-i','sine=frequency=440:sample_rate=48000:duration=2',
        '-c:v','libx264','-preset','ultrafast','-pix_fmt','yuv420p',
        '-c:a','aac','-shortest',clip0)
    run('-f','lavfi','-i','testsrc2=size=160x90:rate=30:duration=2',
        '-c:v','libx264','-preset','ultrafast','-pix_fmt','yuv420p',clip1)
    run('-f','lavfi','-i','sine=frequency=750:sample_rate=48000:duration=2.4',
        '-c:a','pcm_s16le',song)
    picture=(
        '[0:v]trim=start=0.500000:end=1.500000,setpts=PTS-STARTPTS,fps=30.000000,'
        'scale=160:90:force_original_aspect_ratio=decrease,pad=160:90:(ow-iw)/2:(oh-ih)/2:black,'
        'setsar=1,format=yuv420p[v0];\n'
        '[1:v]trim=start=0.000000:end=1.000000,setpts=PTS-STARTPTS,fps=30.000000,'
        'scale=160:90:force_original_aspect_ratio=decrease,pad=160:90:(ow-iw)/2:(oh-ih)/2:black,'
        'setsar=1,format=yuv420p[v1];\n'
        '[v0][v1]concat=n=2:v=1:a=0[video];\n'
    )
    sound_clip=(
        '[0:a]atrim=start=0.500000:end=1.500000,asetpts=PTS-STARTPTS,aresample=48000,'
        'aformat=channel_layouts=stereo,apad=whole_dur=1.000000,'
        'atrim=duration=1.000000[ac0];\n'
        'anullsrc=r=48000:cl=stereo,atrim=duration=1.000000,'
        'asetpts=PTS-STARTPTS[ac1];\n'
        '[ac0][ac1]concat=n=2:v=0:a=1[aout]'
    )
    sound_song=(
        '[2:a]atrim=duration=2.000000,asetpts=PTS-STARTPTS,aresample=48000,'
        'aformat=channel_layouts=stereo,apad=whole_dur=2.000000,'
        'atrim=duration=2.000000[aout]'
    )
    for label, sound, inputs in [('clips',sound_clip,[clip0,clip1]),
                                 ('song',sound_song,[clip0,clip1,song])]:
        af=d/(label+'_audio.txt'); vf=d/(label+'_export.txt')
        af.write_text(sound)
        vf.write_text(picture+sound+';\n[video]format=yuv420p[master];\n[master]null[vout]')
        raw=d/(label+'_preview.wav'); video=d/(label+'_export.mp4')
        ins=[x for f in inputs for x in ('-i',str(f))]
        run(*ins,'-filter_complex',af.read_text(encoding='utf-8'),'-map','[aout]',
            '-ac','2','-ar','48000','-c:a','pcm_s16le',raw)
        run(*ins,'-filter_complex',vf.read_text(encoding='utf-8'),'-map','[vout]','-map','[aout]',
            '-c:v','libx264','-preset','ultrafast','-c:a','aac','-t','2',video)
        from_export=d/(label+'_decoded.wav')
        run('-i',video,'-vn','-ar','48000','-ac','2','-c:a','pcm_s16le',from_export)
        preview=read_samples(raw); decoded=read_samples(from_export)
        same_length(preview,decoded)
        assert len(preview) >= 48000*2*1.98
        score=correlation(preview,decoded)
        assert score > 0.97, (label,score)
        if label=='clips':
            first=preview[:48000*2]
            second=preview[48000*2:]
            rms1=(sum(x*x for x in first[::8])/len(first[::8]))**0.5
            rms2=(sum(x*x for x in second[::8])/len(second[::8]))**0.5
            assert rms1 > 0.01 and rms2 < 0.001, (rms1,rms2)
        print(f'PASS {label}: 2.0s audio, export/preview correlation {score:.5f}')
print('PASS shared audio topology smoke tests')
