# Runs a pipe-protocol smoke test against the built renderer; no Outlook, registry or PDF files.
param([Parameter(Mandatory = $true)][string]$WorkerPath)
$ErrorActionPreference = 'Stop'
$WorkerPath = (Resolve-Path -LiteralPath $WorkerPath).Path
$encoding = [Text.Encoding]::ASCII
# An original, two-page PDF with a solid rectangle and different page orientations.
$objects = @(
    '<< /Type /Catalog /Pages 2 0 R >>',
    '<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>',
    '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 200] /Resources << >> /Contents 5 0 R >>',
    '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << >> /Contents 5 0 R >>',
    "<< /Length 15 >>`nstream`n0 0 50 50 re f`nendstream"
)
$pdf = "%PDF-1.4`n"
$offsets = @()
for ($i = 0; $i -lt $objects.Count; $i++) {
    $offsets += $encoding.GetByteCount($pdf)
    $pdf += "$($i + 1) 0 obj`n$($objects[$i])`nendobj`n"
}
$xref = $encoding.GetByteCount($pdf)
$pdf += "xref`n0 6`n0000000000 65535 f `n"
foreach ($offset in $offsets) { $pdf += "{0:D10} 00000 n `n" -f $offset }
$pdf += "trailer`n<< /Size 6 /Root 1 0 R >>`nstartxref`n$xref`n%%EOF`n"
$bytes = $encoding.GetBytes($pdf)
$process = [Diagnostics.Process]::new()
$process.StartInfo.FileName = $WorkerPath
$process.StartInfo.UseShellExecute = $false
$process.StartInfo.CreateNoWindow = $true
$process.StartInfo.RedirectStandardInput = $true
$process.StartInfo.RedirectStandardOutput = $true
$process.StartInfo.RedirectStandardError = $true
function Read-Exactly([int]$Length) {
    $data = [byte[]]::new($Length)
    $pos = 0
    while ($pos -lt $Length) {
        $task = $process.StandardOutput.BaseStream.ReadAsync($data, $pos, $Length - $pos)
        if (-not $task.Wait(30000)) { throw 'PDF++ preview worker timed out.' }
        if ($task.Result -eq 0) { throw 'PDF++ preview worker ended early.' }
        $pos += $task.Result
    }
    return ,$data
}
function Read-U32 { [BitConverter]::ToUInt32((Read-Exactly 4), 0) }
try {
    [void]$process.Start()
    $stderr = $process.StandardError.ReadToEndAsync()
    $writer = [IO.BinaryWriter]::new($process.StandardInput.BaseStream)
    $writer.Write($encoding.GetBytes('PVP1'))
    $writer.Write([uint32]$bytes.Length)
    $writer.Write($bytes)
    $writer.Flush()
    if ((Read-U32) -ne 0 -or (Read-U32) -ne 2) { throw 'Worker did not open the two-page PDF.' }
    $geometry = Read-Exactly 16
    if ([BitConverter]::ToSingle($geometry, 0) -ge [BitConverter]::ToSingle($geometry, 4) -or
        [BitConverter]::ToSingle($geometry, 8) -le [BitConverter]::ToSingle($geometry, 12)) {
        throw 'Worker returned incorrect page geometry.'
    }
    foreach ($page in 0, 1) {
        $writer.Write([uint32]$page)
        $writer.Write([uint32]100)
        $writer.Flush()
        $status = Read-U32
        if ($status -ne 0 -and $status -ne 4) { throw "Page $page could not be rendered." }
        $w = Read-U32
        $h = Read-U32
        if ($w -eq 0 -or $h -eq 0 -or $w -gt 4096 -or $h -gt 4096 -or ([long]$w * $h) -gt 8000000) {
            throw 'Worker returned invalid dimensions.'
        }
        if (($page -eq 0 -and $w -ge $h) -or ($page -eq 1 -and $h -ge $w)) { throw 'Incorrect page orientation.' }
        $pixels = Read-Exactly ([int]($w * $h * 4))
        $dark = $false
        for ($i = 0; $i -lt $pixels.Length; $i += 4) {
            if ($pixels[$i] -lt 100 -and $pixels[$i + 3] -eq 255) { $dark = $true; break }
        }
        if (-not $dark) { throw 'The rendered page does not contain the test rectangle.' }
    }
    $writer.Dispose()
    if (-not $process.WaitForExit(30000) -or $process.ExitCode -ne 0) { throw 'Preview worker did not exit cleanly.' }
    Write-Host 'Preview worker smoke test passed (two pages, orientations, raster pixels and clean exit).'
}
finally {
    try { if (-not $process.HasExited) { $process.Kill() } } catch { }
    $process.Dispose()
}
