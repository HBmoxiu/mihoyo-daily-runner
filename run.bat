@echo off
setlocal
cd /d "%~dp0"
set "ROOT=%~dp0"
set "UI_EXE=%ROOT%frontend\MihoyoDailyRunner.UI\bin\x64\Release\net8.0-windows10.0.19041.0\MihoyoDailyRunner.UI.exe"
set "BACKEND_EXE=%ROOT%backend\target\release\mihoyo-runner-backend.exe"

if not exist "%BACKEND_EXE%" (
    echo [1/2] Building Rust backend...
    pushd "%ROOT%backend"
    cargo build --release
    if errorlevel 1 (
        echo Backend build failed.
        pause
        exit /b 1
    )
    popd
)

if not exist "%UI_EXE%" (
    echo [2/2] Building WinUI 3 frontend...
    pushd "%ROOT%frontend\MihoyoDailyRunner.UI"
    dotnet build -c Release -p:Platform=x64
    if errorlevel 1 (
        echo Frontend build failed.
        pause
        exit /b 1
    )
    popd
)

if not exist "%UI_EXE%" (
    echo UI executable not found: "%UI_EXE%"
    pause
    exit /b 1
)

echo Starting Mihoyo Daily Runner...
start "" /D "%ROOT%" "%UI_EXE%"
