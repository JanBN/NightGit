@echo off
rem Builds the release version and puts it into dist\NightGit.exe
rem Usage: build.bat [patch^|minor^|major^|nobump] [nopause]
rem The version in Cargo.toml is raised first (patch by default) and put back if the build fails.
setlocal
set "BUMP=patch"
set "NOPAUSE="
for %%a in (%*) do (
    if /i "%%a"=="nopause" (set "NOPAUSE=1") else set "BUMP=%%a"
)
cd /d "%~dp0"
set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"

where cargo >nul 2>nul
if errorlevel 1 (
    echo ERROR: Rust ^(cargo^) not found. Install it from https://rustup.rs
    goto :fail
)

copy /y Cargo.toml "%TEMP%\nightgit-Cargo.toml.bak" >nul
copy /y Cargo.lock "%TEMP%\nightgit-Cargo.lock.bak" >nul
powershell -NoProfile -ExecutionPolicy Bypass -File tools\bump-version.ps1 %BUMP%
if errorlevel 1 goto :fail

cargo build --release
if errorlevel 1 goto :restore

if not exist dist mkdir dist
copy /y target\release\nightgit.exe dist\NightGit.exe >nul
if errorlevel 1 (
    echo ERROR: could not overwrite dist\NightGit.exe - close the running NightGit and try again.
    goto :restore
)

echo.
echo DONE: %~dp0dist\NightGit.exe
if not defined NOPAUSE pause
exit /b 0

:restore
copy /y "%TEMP%\nightgit-Cargo.toml.bak" Cargo.toml >nul
copy /y "%TEMP%\nightgit-Cargo.lock.bak" Cargo.lock >nul

:fail
echo.
echo BUILD FAILED
if not defined NOPAUSE pause
exit /b 1
