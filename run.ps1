# Windows PowerShell 5.1 or newer. Pass PDF paths as arguments.
$ErrorActionPreference = 'Stop'
Push-Location -LiteralPath $PSScriptRoot
$previousFonts = $env:CRAFT_FONTS_DIR
try {
    $fonts = Join-Path (Split-Path -Parent $PSScriptRoot) 'craft-fonts'
    if (-not $previousFonts -and (Test-Path -LiteralPath (Join-Path $fonts 'fonts\manifest.txt') -PathType Leaf)) {
        $env:CRAFT_FONTS_DIR = $fonts
    }
    cargo run --locked --release -p pdfcraft --bin pdfplusplus -- @args
    if ($LASTEXITCODE -ne 0) { throw "PDF++ build or launch failed (exit $LASTEXITCODE)." }
}
finally {
    $env:CRAFT_FONTS_DIR = $previousFonts
    Pop-Location
}
