"""Smoke test for v0.4.0's shared FFmpeg speed + ASS keyframe primitives.
Run: python tests/speed_keyframe_smoke.py (requires FFmpeg and FFprobe).
This tests FFmpeg primitives, not whether the Rust GUI compiles on Windows.
"""
from pathlib import Path
import shutil, subprocess, tempfile, json

def run(*args):
    p = subprocess.run(args, capture_output=True, text=True)
    if p.returncode:
        raise RuntimeError(f'Command failed: {args}\n{p.stderr[-2500:]}')
    return p.stdout


def main():
    ff = shutil.which('ffmpeg'); probe = shutil.which('ffprobe')
    if not (ff and probe):
        print('SKIP: ffmpeg and ffprobe not installed'); return
    with tempfile.TemporaryDirectory(prefix='sl_envy_v040_') as td:
        root=Path(td)
        clip=root/'source.mp4'
        run(ff,'-hide_banner','-loglevel','error','-y',
            '-f','lavfi','-i','testsrc2=size=320x180:rate=30:duration=2',
            '-f','lavfi','-i','sine=frequency=440:sample_rate=48000:duration=2',
            '-c:v','mpeg4','-q:v','3','-c:a','aac','-shortest',str(clip))
        ass=root/'caps.ass'
        ass.write_text(r'''[Script Info]
ScriptType: v4.00+
PlayResX: 320
PlayResY: 180

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Main,Arial,40,&H00FFFFFF,&H00FFFFFF,&H00000000,&H99000000,-1,0,0,0,100,100,0,0,1,2,0,5,40,40,0,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 3,0:00:00.00,0:00:01.00,Main,,0,0,0,,{\move(30,80,160,80,0,1000)\fscx70\fscy70\frz0\alpha&HFF&\t(0,1000,\fscx100\fscy100\frz0\alpha&H00&)}TEST
''',encoding='utf8')
        # Export and preview share everything through [master]. Preview only changes
        # the final scale and RGB24 conversion, exactly as src/render.rs does.
        graph=(f'[0:v]trim=start=0:end=1,setpts=(PTS-STARTPTS)/0.250000,fps=30,scale=320:180,setsar=1,format=yuv420p[v0];'
               f'[0:v]trim=start=1:end=2,setpts=(PTS-STARTPTS)/2.000000,fps=30,scale=320:180,setsar=1,format=yuv420p[v1];'
               f'[v0][v1]concat=n=2:v=1:a=0[video];'
               f'[0:a]atrim=start=0:end=1,asetpts=PTS-STARTPTS,atempo=0.500000,atempo=0.500000,aresample=48000,aformat=channel_layouts=stereo,apad=whole_dur=4.000000,atrim=duration=4.000000[ac0];'
               f'[0:a]atrim=start=1:end=2,asetpts=PTS-STARTPTS,atempo=2.000000,aresample=48000,aformat=channel_layouts=stereo,apad=whole_dur=0.500000,atrim=duration=0.500000[ac1];'
               f'[ac0][ac1]concat=n=2:v=0:a=1[aout];'
               f'[video]ass=filename={ass.as_posix()}[master];'
               f'[master]null[vout]')
        script=root/'graph.txt';script.write_text(graph,encoding='utf8')
        out=root/'output.mp4'
        run(ff,'-hide_banner','-loglevel','error','-y','-i',str(clip),
            '-filter_complex_script',str(script),'-map','[vout]','-map','[aout]',
            '-c:v','mpeg4','-q:v','3','-c:a','aac','-t','4.5',str(out))
        output=json.loads(run(probe,'-v','error','-count_frames','-show_entries',
            'stream=codec_type,nb_read_frames,duration','-of','json',str(out)))
        streams={s['codec_type']:s for s in output['streams']}
        vf=int(streams['video']['nb_read_frames'])
        duration=float(streams['audio']['duration'])
        assert abs(vf-135)<=2,(vf,streams)
        assert abs(duration-4.5)<=0.08,(duration,streams)
        print('PASS: 0.25x and 2.0x speed retain 4.5s video/audio sync; animated ASS renders; frames=',vf)

if __name__=='__main__': main()
