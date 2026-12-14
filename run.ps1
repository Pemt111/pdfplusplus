# Windows PowerShell 5.1 or newer. Pass PDF paths as arguments.
$ErrorActionPreference = 'Stop'
Push-Location -LiteralPath $PSScriptRoot
$previousFonts = $env:CRAFT_FONTS_DIR
try {
    $fonts = Join-Path (Split-Path -Parent $PSScriptRoot) 'craft-fonts'
    if (-not $previousFonts -and (Test-Path -LiteralPath (Join-Path $fonts 'fonts\manifest.txt') -PathType Leaf)) {
        $env:CRAFT_FONTS_DIR = $fonts
    }
    cargo build --locked --release -p pdfcraft --bin pdfplusplus
    if ($LASTEXITCODE -ne 0) { throw "PDF++ build failed (exit $LASTEXITCODE)." }

    # Keep Cargo's Rust-compatible target name and release cache; launch the branded executable.
    $targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $PSScriptRoot 'target' }
    $release = Join-Path $targetDir 'release'
    $source = Join-Path $release 'pdfplusplus.exe'
    $app = Join-Path $release 'PDF++.exe'
    Copy-Item -LiteralPath $source -Destination $app -Force
    & $app @args
    if ($LASTEXITCODE -ne 0) { throw "PDF++ launch failed (exit $LASTEXITCODE)." }
}
finally {
    $env:CRAFT_FONTS_DIR = $previousFonts
    Pop-Location
}
