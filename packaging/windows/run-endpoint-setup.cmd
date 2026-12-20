@echo off
setlocal
powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "Start-Process powershell.exe -Verb RunAs -ArgumentList '-NoExit','-NoProfile','-ExecutionPolicy','Bypass','-File','\"%~dp0tools\rename-vbcable-endpoints.ps1\"'"
if errorlevel 1 (
  echo Could not start the elevated endpoint setup helper.
  pause
)
endlocal
