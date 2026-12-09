@echo off
setlocal
cd /d "%~dp0"
echo Sl-Envy Native Rust 0.8.3 - Windows 10 / 11 x64
where cargo >nul 2>&1
if errorlevel 1 (
 echo ERROR: Cargo not found. Install the Rust MSVC toolchain and C++ Build Tools first.
 pause
 exit /b 1
)
echo.
echo Checking the Rust project...
cargo test --workspace --locked
if errorlevel 1 (
 echo TESTS FAILED. No release EXE was built.
 pause
 exit /b 1
)
echo.
echo Building the native Rust release...
cargo build --release --locked
if errorlevel 1 (
 echo BUILD FAILED. See compiler errors above.
 pause
 exit /b 1
)
echo.
set "TRACK_CSC=%SystemRoot%\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
"%TRACK_CSC%" /nologo /target:winexe /platform:x64 /optimize+ /win32icon:assets\sl-envy.ico /reference:System.Windows.Forms.dll /reference:System.Drawing.dll /reference:System.Runtime.Serialization.dll /out:target\release\Sl-Envy.Tracks.exe windows\Tracks.cs
if errorlevel 1 exit /b 1
copy /y windows\Sl-Envy.Tracks.exe.config target\release\ >nul
powershell -NoProfile -ExecutionPolicy Bypass -File windows\build-gameplay-ai.ps1
if errorlevel 1 exit /b 1
echo Build succeeded: target\release\sl-envy-native.exe
echo FFmpeg is also required alongside the EXE or in your PATH.
pause
