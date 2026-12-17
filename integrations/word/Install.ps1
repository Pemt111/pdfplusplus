# Windows PowerShell 5.1 or newer; run with Word closed.
[CmdletBinding(DefaultParameterSetName = 'Install')]
param(
    [Parameter(ParameterSetName = 'Install')]
    [string]$PdfPlusPlusPath,
    [Parameter(ParameterSetName = 'Install')]
    [string]$TemplatePath,
    [string]$StartupPath,
    [Parameter(ParameterSetName = 'Uninstall', Mandatory = $true)]
    [switch]$Uninstall
)
$ErrorActionPreference = 'Stop'
function Show-Step([string]$Message) {
    Write-Host ('[{0:HH:mm:ss}] {1}' -f (Get-Date), $Message)
}
Show-Step 'Checking Word is closed and locating PDF++...'
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..')).Path
$settings = 'HKCU:\Software\VB and VBA Program Settings\PDF++\Word'
if (Get-Process -Name WINWORD -ErrorAction SilentlyContinue) {
    throw 'Close all Word windows before installing or uninstalling the PDF++ integration.'
}
if (-not $Uninstall) {
    if (-not $PdfPlusPlusPath) {
        $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
        if (-not [IO.Path]::IsPathRooted($target)) { $target = Join-Path $repo $target }
        $PdfPlusPlusPath = Join-Path $target 'release\PDF++.exe'
    }
    if (-not (Test-Path -LiteralPath $PdfPlusPlusPath -PathType Leaf)) {
        throw "PDF++ executable not found: $PdfPlusPlusPath. Build it first with run.ps1, or pass -PdfPlusPlusPath."
    }
    $PdfPlusPlusPath = (Resolve-Path -LiteralPath $PdfPlusPlusPath).Path
    if ($TemplatePath) { $TemplatePath = (Resolve-Path -LiteralPath $TemplatePath).Path }
}

# When the actual STARTUP directory and a source template are already known,
# packaging/uninstalling can be performed without starting Word at all.
if ($StartupPath) {
    if (-not [IO.Path]::IsPathRooted($StartupPath)) { throw '-StartupPath must be an absolute path.' }
    $startup = [IO.Path]::GetFullPath($StartupPath)
    $destination = Join-Path $startup 'PDF++.dotm'
}

# Generate a real macro-enabled template in a temporary directory.
# Do not change AccessVBOM, trusted locations, or macro security.
$work = Join-Path ([IO.Path]::GetTempPath()) ('pdfplusplus-word-' + [Guid]::NewGuid())
[void](New-Item -ItemType Directory -Path $work)
$package = Join-Path $work 'PDF++.dotm'
$word = $null
$doc = $null
$project = $null
$module = $null
try {
    if ($StartupPath -and ($Uninstall -or $TemplatePath)) {
        Show-Step "Using supplied Word STARTUP directory: $startup (no Word COM calls)."
    }
    else {
        try {
            Show-Step 'Starting Microsoft Word via COM...'
            $word = New-Object -ComObject Word.Application
            Show-Step 'Word started. Showing Word so any prompts can be answered...'
            $word.Visible = $true
            Show-Step 'Reading Word STARTUP directory...'
            if (-not $StartupPath) { $startup = [string]$word.Options.DefaultFilePath(8) } # wdStartupPath
            if (-not $startup) { throw 'Word did not return a STARTUP directory.' }
            $destination = Join-Path $startup 'PDF++.dotm'
            Show-Step "Word STARTUP directory: $startup"
            if (-not $Uninstall -and -not $TemplatePath) {
                Show-Step 'Creating blank Word template...'
                $doc = $word.Documents.Add()
                try {
                    Show-Step 'Accessing VBA project...'
                    $project = $doc.VBProject
                    Show-Step 'Importing PDF++ VBA module...'
                    $module = $project.VBComponents.Import((Join-Path $PSScriptRoot 'ConvertToPDF.bas'))
                }
                catch {
                    throw "Word denied programmatic VBA project access or import failed. No security settings were changed. See README.md for manual template creation and -TemplatePath. Details: $_"
                }
                Show-Step 'Saving macro-enabled template (.dotm). Check the Word window for any prompts...'
                $doc.SaveAs2($package, 15) # wdFormatXMLTemplateMacroEnabled
            }
        }
        finally {
            Show-Step 'Releasing Word VBA objects...'
            if ($module) { [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($module) }
            if ($project) { [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($project) }
            try {
                if ($doc) {
                    Show-Step 'Closing temporary Word document...'
                    $noSave = 0 # wdDoNotSaveChanges
                    try { $doc.Close([ref]$noSave) } finally { [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($doc) }
                }
            }
            finally {
                if ($word) {
                    Show-Step 'Quitting Word automation instance...'
                    $noSave = 0 # wdDoNotSaveChanges
                    try { $word.Quit([ref]$noSave) } finally { [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($word) }
                }
            }
        }

    }

    if ($Uninstall) {
        Show-Step 'Removing installed Word integration...'
        if (Test-Path -LiteralPath $destination) { Remove-Item -LiteralPath $destination -Force }
        if (Test-Path -LiteralPath $settings) { Remove-ItemProperty -LiteralPath $settings -Name Executable -ErrorAction SilentlyContinue }
        Write-Host 'PDF++ Word integration removed.'
        return
    }
    if ($TemplatePath) {
        Show-Step 'Copying supplied Word template...'
        Copy-Item -LiteralPath $TemplatePath -Destination $package
    }
    Show-Step 'Preparing PDF++ icon and packaging libraries...'

    Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
    # The application ICO already contains PNG frames. Copy the small menu icon
    # directly, preserving transparency instead of rendering it through GDI+.
    $ico = [IO.File]::ReadAllBytes((Join-Path $repo 'assets\app-icon\pdfplusplus.ico'))
    $png = Join-Path $work 'pdfplusplus.png'
    if ($ico.Length -lt 6 -or [BitConverter]::ToUInt16($ico, 0) -ne 0 -or [BitConverter]::ToUInt16($ico, 2) -ne 1) {
        throw 'PDF++ application icon is not a valid ICO file.'
    }
    $count = [BitConverter]::ToUInt16($ico, 4)
    if (6 + 16 * $count -gt $ico.Length) { throw 'PDF++ application icon has an invalid frame table.' }
    for ($i = 0; $i -lt $count; $i++) {
        $entry = 6 + 16 * $i
        if ($ico[$entry] -ne 16 -or $ico[$entry + 1] -ne 16) { continue }
        $length = [BitConverter]::ToUInt32($ico, $entry + 8)
        $offset = [BitConverter]::ToUInt32($ico, $entry + 12)
        if ($offset -lt 6 + 16 * $count -or $length -lt 8 -or ([long]$offset + $length) -gt $ico.Length) {
            throw 'PDF++ application icon has an invalid small frame.'
        }
        $frame = [byte[]]::new([int]$length)
        [Array]::Copy($ico, [int]$offset, $frame, 0, [int]$length)
        if ([BitConverter]::ToString($frame, 0, 8) -ne '89-50-4E-47-0D-0A-1A-0A') {
            throw 'PDF++ small icon frame is not a PNG.'
        }
        [IO.File]::WriteAllBytes($png, $frame)
        break
    }
    if (-not (Test-Path -LiteralPath $png -PathType Leaf)) { throw 'PDF++ application icon has no 16x16 PNG frame.' }

    function Read-Part($zip, [string]$name) {
        $entry = $zip.GetEntry($name)
        if (-not $entry) { throw "Template is missing $name." }
        $reader = [IO.StreamReader]::new($entry.Open())
        try { $reader.ReadToEnd() } finally { $reader.Dispose() }
    }
    function Write-Part($zip, [string]$name, [string]$content) {
        $old = $zip.GetEntry($name)
        if ($old) { $old.Delete() }
        $writer = [IO.StreamWriter]::new($zip.CreateEntry($name).Open(), [Text.UTF8Encoding]::new($false))
        try { $writer.Write($content) } finally { $writer.Dispose() }
    }

    Show-Step 'Packaging Backstage menu and icon into template...'
    $zip = [IO.Compression.ZipFile]::Open($package, [IO.Compression.ZipArchiveMode]::Update)
    try {
        if (-not $zip.GetEntry('word/vbaProject.bin')) {
            throw 'The template has no VBA project. Import ConvertToPDF.bas and save as a .dotm first.'
        }
        [xml]$types = Read-Part $zip '[Content_Types].xml'
        $main = @($types.DocumentElement.ChildNodes | Where-Object { $_.PartName -eq '/word/document.xml' })
        if ($main.Count -ne 1 -or $main[0].ContentType -ne 'application/vnd.ms-word.template.macroEnabledTemplate.main+xml') {
            throw 'The supplied file is not a macro-enabled Word template (.dotm).'
        }
        $relNs = 'http://schemas.openxmlformats.org/package/2006/relationships'
        $uiType = 'http://schemas.microsoft.com/office/2007/relationships/ui/extensibility'
        [xml]$rels = Read-Part $zip '_rels/.rels'
        if (@($rels.DocumentElement.ChildNodes | Where-Object { $_.Type -eq $uiType -or $_.Type -eq 'http://schemas.microsoft.com/office/2006/relationships/ui/extensibility' }).Count) {
            throw 'Use a fresh template without existing custom Ribbon XML.'
        }
        $rel = $rels.CreateElement('Relationship', $relNs)
        $rel.SetAttribute('Id', 'rIdPDFPlusPlus')
        $rel.SetAttribute('Type', $uiType)
        $rel.SetAttribute('Target', 'customUI/customUI14.xml')
        [void]$rels.DocumentElement.AppendChild($rel)
        Write-Part $zip '_rels/.rels' $rels.OuterXml
        Write-Part $zip 'customUI/customUI14.xml' ([IO.File]::ReadAllText((Join-Path $PSScriptRoot 'customUI.xml')))
        Write-Part $zip 'customUI/_rels/customUI14.xml.rels' '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="pdfplusplusIcon" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="pdfplusplus.png"/></Relationships>'
        [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $png, 'customUI/pdfplusplus.png')
        foreach ($part in @(@('/customUI/customUI14.xml', 'application/xml'), @('/customUI/pdfplusplus.png', 'image/png'))) {
            $override = $types.CreateElement('Override', $types.DocumentElement.NamespaceURI)
            $override.SetAttribute('PartName', $part[0])
            $override.SetAttribute('ContentType', $part[1])
            [void]$types.DocumentElement.AppendChild($override)
        }
        Write-Part $zip '[Content_Types].xml' $types.OuterXml
    }
    finally { $zip.Dispose() }

    Show-Step 'Installing template in Word STARTUP directory...'
    [void](New-Item -ItemType Directory -Path $startup -Force)
    Copy-Item -LiteralPath $package -Destination $destination -Force
    Show-Step 'Registering PDF++ executable path...'
    if (-not (Test-Path -LiteralPath $settings)) { [void](New-Item -Path $settings -Force) }
    [void](New-ItemProperty -LiteralPath $settings -Name Executable -Value $PdfPlusPlusPath -PropertyType String -Force)
    Write-Host "Installed: $destination"
    Write-Host 'Open Word and choose File > Save as PDF++.'
}
finally {
    Show-Step 'Cleaning up temporary files...'
    Remove-Item -LiteralPath $work -Recurse -Force
}
