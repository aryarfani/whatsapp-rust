#Requires -Version 5.1

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$previousGenerator = $env:CMAKE_GENERATOR
$previousPassword = $env:CALL_RECORDER_PASSWORD
$previousOpenRouterKey = $env:OPENROUTER_API_KEY
$toolchain = '+1.100.0-x86_64-pc-windows-gnu'

Push-Location -LiteralPath $PSScriptRoot
try {
    if (-not $env:CMAKE_GENERATOR) {
        $env:CMAKE_GENERATOR = 'Ninja'
    }

    if ([string]::IsNullOrWhiteSpace($env:OPENROUTER_API_KEY) -and (Test-Path -LiteralPath 'data/openrouter.key' -PathType Leaf)) {
        $env:OPENROUTER_API_KEY = (Get-Content -LiteralPath 'data/openrouter.key' -Raw).Trim()
    }

    if (-not (Test-Path -LiteralPath 'web/dist/index.html')) {
        Push-Location -LiteralPath 'web'
        try {
            npm.cmd ci
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
            npm.cmd run build
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        } finally {
            Pop-Location
        }
    }

    if ([string]::IsNullOrWhiteSpace($env:CALL_RECORDER_PASSWORD)) {
        $env:CALL_RECORDER_PASSWORD = [Environment]::GetEnvironmentVariable('CALL_RECORDER_PASSWORD', 'User')
    }

    if ([string]::IsNullOrWhiteSpace($env:CALL_RECORDER_PASSWORD)) {
        # Let the app check its saved password before prompting for initial setup.
        $env:CALL_RECORDER_PASSWORD = $null
        $needsPassword = $false
        # Windows PowerShell treats redirected native stderr as error records.
        $ErrorActionPreference = 'Continue'
        try {
            cargo.exe $toolchain run --locked 2>&1 | ForEach-Object {
                $line = $_.ToString()
                if ($line -eq 'Error: Set CALL_RECORDER_PASSWORD before starting Call Recorder') {
                    $needsPassword = $true
                } elseif (-not $needsPassword) {
                    Write-Host $line
                }
            }
        } finally {
            $ErrorActionPreference = 'Stop'
        }
        if (-not $needsPassword) { exit $LASTEXITCODE }
        $password = Read-Host 'Dashboard password' -AsSecureString
        try {
            $env:CALL_RECORDER_PASSWORD = [System.Net.NetworkCredential]::new('', $password).Password
        } finally {
            $password.Dispose()
        }
    }

    cargo.exe $toolchain run --locked
    exit $LASTEXITCODE
} finally {
    $env:CMAKE_GENERATOR = $previousGenerator
    $env:CALL_RECORDER_PASSWORD = $previousPassword
    $env:OPENROUTER_API_KEY = $previousOpenRouterKey
    Pop-Location
}
