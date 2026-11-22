@echo off
setlocal
cd /d "%~dp0"
if not exist "target\release\sl-envy-native.exe" (
 echo Sl-Envy native is not compiled yet. Run build_windows.cmd first.
 pause
 exit /b 1
)
start "Sl-Envy Native" "target\release\sl-envy-native.exe"
