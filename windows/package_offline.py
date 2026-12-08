"""Build the offline Windows executable from an explicitly staged runtime directory."""
import hashlib
from pathlib import Path
import os
import subprocess
import sys
import tempfile
import zipfile

runtime, output = map(lambda name: Path(name).resolve(), sys.argv[1:])
files = sorted(path for path in runtime.rglob('*') if path.is_file())
required = ['SL-Envy.exe', 'assistant/model.gguf', 'assistant/envy.gguf', 'assistant/llama-completion.exe',
            'speech/whisper-cli.exe', 'ffmpeg.exe', 'ffprobe.exe', 'foreground-ai/gameplay-matte.exe']
required.extend('speech/ggml-' + model + '.bin' for model in ('tiny-q5_1','base-q5_1','small-q5_1','medium-q5_0','large-v3-q5_0'))
for name in required:
    if not (runtime / name).is_file():
        raise SystemExit(f'Missing {name}')
def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest().upper()
manifest = ''.join(f'{digest(path)}  {path.stat().st_size} {path.relative_to(runtime).as_posix()}\n' for path in files).encode()
with tempfile.TemporaryDirectory(dir=output.parent) as build:
    build = Path(build)
    source = build / 'Launcher.cs'
    source.write_text(Path(__file__).with_name('OfflineLauncher.cs').read_text().replace('MANIFEST_HASH', hashlib.sha256(manifest).hexdigest().upper()), encoding='utf8')
    exe = build / 'SL-Envy-Offline.exe'
    compiler = Path(os.environ['WINDIR']) / 'Microsoft.NET/Framework64/v4.0.30319/csc.exe'
    subprocess.run([str(compiler), '/nologo', '/target:winexe', '/platform:x64', '/optimize+', '/out:'+str(exe),
                    '/win32icon:'+str(Path(__file__).resolve().parents[1]/'assets/sl-envy.ico'),
                    '/reference:System.IO.Compression.dll', '/reference:System.IO.Compression.FileSystem.dll',
                    '/reference:System.Windows.Forms.dll', str(source)], check=True)
    with zipfile.ZipFile(exe,'a',compression=zipfile.ZIP_DEFLATED,compresslevel=1) as archive:
        archive.writestr('package.sha256',manifest)
        for path in files:
            archive.write(path,path.relative_to(runtime).as_posix())
    exe.replace(output)

