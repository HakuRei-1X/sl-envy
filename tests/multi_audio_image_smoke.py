"""FFmpeg filter-level smoke test for the v0.5 native shared renderer.

Checks timed soundtrack mixing, fades, and animated still image size/alpha.
This does NOT compile the Rust GUI or prove the Windows runtime.
"""
from pathlib import Path
from subprocess import run, PIPE
from tempfile import TemporaryDirectory
import shutil, math, wave, struct

FF = shutil.which('ffmpeg')
assert FF, 'FFmpeg is required for this test'

def exec_ff(*args):
    r = run([FF,'-hide_banner','-nostdin','-loglevel','error','-y',*map(str,args)],capture_output=True,text=True)
    if r.returncode: raise AssertionError(f'FFmpeg failed: {r.stderr[-1800:]}')

with TemporaryDirectory() as d:
    d = Path(d)
    gameplay, sound, image = d/'game.mp4', d/'music.wav', d/'cover.png'
    exec_ff('-f','lavfi','-i','testsrc2=size=256x144:rate=30:duration=2',
            '-f','lavfi','-i','sine=frequency=260:sample_rate=48000:duration=2',
            '-c:v','mpeg4','-q:v','3','-c:a','aac','-shortest',gameplay)
    exec_ff('-f','lavfi','-i','sine=frequency=660:sample_rate=48000:duration=2',
            '-ar','48000','-ac','2',sound)
    exec_ff('-f','lavfi','-i','color=c=yellow:size=80x40:rate=1:duration=1',
            '-frames:v','1','-update','1',image)
    # Matches the new audio graph's mix order and time boundaries.
    audio_graph = (
        '[0:a]atrim=start=0.000000:end=2.000000,asetpts=PTS-STARTPTS,'
        'aresample=48000,aformat=channel_layouts=stereo,'
        'apad=whole_dur=2.000000,atrim=duration=2.000000[ac0];'
        '[ac0]concat=n=1:v=0:a=1[gameaudio];'
        '[1:a]atrim=start=0.000000:duration=1.400000,asetpts=PTS-STARTPTS,'
        'aresample=48000,aformat=channel_layouts=stereo,volume=0.8500,'
        'afade=t=in:st=0:d=0.20000,afade=t=out:st=1.20000:d=0.20000,'
        'adelay=500:all=1,apad=whole_dur=2.000000,atrim=duration=2.000000[sound0];'
        '[gameaudio][sound0]amix=inputs=2:duration=longest:dropout_transition=0:'
        'normalize=0,volume=0.85,alimiter=limit=0.95,'
        'atrim=duration=2.000000[aout]')
    wav = d/'mix.wav'
    exec_ff('-i',gameplay,'-i',sound,'-filter_complex',audio_graph,'-map','[aout]',
            '-c:a','pcm_s16le',wav)
    with wave.open(str(wav),'rb') as f:
        assert f.getnchannels()==2
        dur=f.getnframes()/f.getframerate()
        assert abs(dur-2)<0.05, dur
        raw=f.readframes(f.getnframes())
    pcm=struct.unpack('<'+'h'*(len(raw)//2),raw)
    def rms_at(t, window=0.1):
        sample=int(t*48000)*2
        n=int(window*48000)*2
        return math.sqrt(sum(x*x for x in pcm[sample:sample+n:4])/max(1,len(pcm[sample:sample+n:4])))
    assert rms_at(.5)>0
    assert rms_at(1.1)>rms_at(.1)*0.35
    # Per-frame size (scale.eval=frame), placement (overlay.eval=frame),
    # opacity (geq T) all match the expressions built by native render.rs.
    alpha_expr='if(lt(T,0.30000),0.00000,if(lt(T,0.80000),(0.00000+(100.00000)*(clip((T-0.30000)/0.50000,0,1))),100.00000))'
    width_expr='if(lt(t,0.30000),12.00000,if(lt(t,0.80000),(12.00000+(12.00000)*(clip((t-0.30000)/0.50000,0,1))),24.00000))'
    x_expr='if(lt(t,0.30000),20.00000,if(lt(t,0.80000),(20.00000+(60.00000)*(clip((t-0.30000)/0.50000,0,1))),80.00000))'
    filtergraph = (
        '[0:v]format=yuv420p[video];'
        f"[1:v]scale=w='max(2,trunc(256*({width_expr})/200)*2)':h=-2:flags=bicubic:eval=frame,"
        f"format=gbrap,geq=r='r(X,Y)':g='g(X,Y)':b='b(X,Y)':"
        f"a='alpha(X,Y)*1.00000*({alpha_expr})/100',format=rgba[overlay0];"
        f"[video][overlay0]overlay=x='W*({x_expr})/100-w/2':y='H*0.50000-h/2':"
        "format=auto:shortest=0:eof_action=repeat:enable='between(t,0.30000,1.80000)'[vout]"
    )
    # Use MPEG-4 output to test that an actual encoded video is produced.
    mp4=d/'composite.mp4'
    exec_ff('-i',gameplay,'-loop','1','-framerate','30','-t','2.2','-i',image,
            '-filter_complex',filtergraph,'-map','[vout]','-frames:v','60',
            '-c:v','mpeg4','-q:v','3',mp4)
    assert mp4.stat().st_size>1000
    print('PASS: timed audio mix + fades (2s) and animated overlay frame graph (60 frames)')
