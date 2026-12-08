@echo off
rem Builds the release version and puts it into dist\RustGit.exe
setlocal
cd /d "%~dp0"
set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"

where cargo >nul 2>nul
if errorlevel 1 (
    echo ERROR: Rust ^(cargo^) not found. Install it from https://rustup.rs
    goto :fail
)

cargo build --release
if errorlevel 1 goto :fail

if not exist dist mkdir dist
copy /y target\release\rustgit.exe dist\RustGit.exe >nul
if errorlevel 1 (
    echo ERROR: could not overwrite dist\RustGit.exe - close the running RustGit and try again.
    goto :fail
)

echo.
echo DONE: %~dp0dist\RustGit.exe
if /i not "%~1"=="nopause" pause
exit /b 0

:fail
echo.
echo BUILD FAILED
if /i not "%~1"=="nopause" pause
exit /b 1
