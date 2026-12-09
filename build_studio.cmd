@echo off
setlocal
cd /d "%~dp0studio"
echo Sl-Envy Studio (Tauri preview) - Windows 10 / 11 x64
where npm >nul 2>&1
if errorlevel 1 (
 echo ERROR: Node.js not found. Install Node.js 22 or newer first.
 pause
 exit /b 1
)
call npm --prefix ui ci
if errorlevel 1 goto failed
call npm --prefix ui run build
if errorlevel 1 goto failed
cargo build --release --locked
if errorlevel 1 goto failed
echo Build succeeded: studio\target\release\sl-envy-studio.exe
echo Keep WebView2Loader.dll next to the EXE. FFmpeg must be beside it or in PATH.
pause
exit /b 0
:failed
echo BUILD FAILED. See the errors above.
pause
exit /b 1
