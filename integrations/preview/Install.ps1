# Windows PowerShell 5.1, 64-bit Windows. Run as administrator under your own Windows account.
[CmdletBinding(DefaultParameterSetName = 'Install')]
param(
    [Parameter(ParameterSetName = 'Install')]
    [string]$WorkerPath,
    [Parameter(ParameterSetName = 'Uninstall', Mandatory = $true)]
    [switch]$Uninstall
)
$ErrorActionPreference = 'Stop'
if (-not [Environment]::Is64BitOperatingSystem -or -not [Environment]::Is64BitProcess) {
    throw 'Use 64-bit Windows PowerShell on 64-bit Windows.'
}
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = [Security.Principal.WindowsPrincipal]::new($identity)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Run Windows PowerShell as administrator under the same account you use for Outlook.'
}
if (Get-Process -Name OUTLOOK -ErrorAction SilentlyContinue) { throw 'Close classic Outlook before installing or uninstalling.' }

$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..')).Path
$install = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'PDF++ Preview'
$dll = Join-Path $install 'PDF++Preview.dll'
$worker = Join-Path $install 'pdfplusplus-preview-worker.exe'
$stateFile = Join-Path $install 'registration.json'
$clsid = '{40DC2BE5-363A-4E4A-A149-2E913427B109}'
$category = '{8895B1C6-B41F-4C1C-A562-0D564250836F}'
$handlerName = 'PDF++ Preview Handler'
$handlerList = 'SOFTWARE\Microsoft\Windows\CurrentVersion\PreviewHandlers'
$classes = 'SOFTWARE\Classes'
$appid64 = '{9C723527-54FA-4F07-A6DC-4C092CCC10AA}'
$appid32 = '{821C15CB-CBF8-4BB0-B6A1-F593D70F6F15}'
$framework64 = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319'
$framework32 = Join-Path $env:WINDIR 'Microsoft.NET\Framework\v4.0.30319'
$views = @(
    @{ View = [Microsoft.Win32.RegistryView]::Registry64; RegAsm = (Join-Path $framework64 'RegAsm.exe'); AppId = $appid64; Surrogate = (Join-Path $env:WINDIR 'System32\prevhost.exe'); Bitness = 3 },
    @{ View = [Microsoft.Win32.RegistryView]::Registry32; RegAsm = (Join-Path $framework32 'RegAsm.exe'); AppId = $appid32; Surrogate = (Join-Path $env:WINDIR 'SysWOW64\prevhost.exe'); Bitness = 2 }
)
$cu = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::CurrentUser, [Microsoft.Win32.RegistryView]::Registry64)
$cr = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::ClassesRoot, [Microsoft.Win32.RegistryView]::Registry64)

function Get-RegistryValue($Root, [string]$Path, [string]$Name = '') {
    $key = $Root.OpenSubKey($Path)
    if ($key) {
        try { return $key.GetValue($Name, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames) }
        finally { $key.Dispose() }
    }
}
function Set-RegistryValue($Root, [string]$Path, [string]$Name, $Value,
    [Microsoft.Win32.RegistryValueKind]$Kind = [Microsoft.Win32.RegistryValueKind]::String) {
    $key = $Root.CreateSubKey($Path)
    try { $key.SetValue($Name, $Value, $Kind) }
    finally { $key.Dispose() }
}
function Remove-RegistryValue($Root, [string]$Path, [string]$Name) {
    $key = $Root.OpenSubKey($Path, $true)
    if ($key) { try { $key.DeleteValue($Name, $false) } finally { $key.Dispose() } }
}
function Read-State {
    if (Test-Path -LiteralPath $stateFile -PathType Leaf) {
        $state = Get-Content -LiteralPath $stateFile -Raw | ConvertFrom-Json
        if ($state.Sid -ne $identity.User.Value) {
            throw 'The preview handler is installed for a different Windows account. Use that account to uninstall it first.'
        }
        return $state
    }
}
function Close-PreviewCheck {
    if (Get-Process -Name prevhost,pdfplusplus-preview-worker -ErrorAction SilentlyContinue) {
        throw 'Turn off Explorer Preview pane (Alt+P), close Outlook and other previews, and end any remaining prevhost.exe in Task Manager before updating or uninstalling.'
    }
}
function Remove-Installation($State) {
    # Restore only values still owned by PDF++. A newer choice made by another PDF app wins.
    foreach ($association in $State.Associations) {
        if ((Get-RegistryValue $cu $association.Path) -eq $clsid) {
            if ($association.HadValue) {
                Set-RegistryValue $cu $association.Path '' ([string]$association.Value) ([Microsoft.Win32.RegistryValueKind]$association.Kind)
            }
            else { Remove-RegistryValue $cu $association.Path '' }
        }
    }
    foreach ($view in $views) {
        $lm = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, $view.View)
        try {
            if (Test-Path -LiteralPath $dll -PathType Leaf) {
                & $view.RegAsm $dll /unregister /nologo | Out-Host
                if ($LASTEXITCODE -ne 0) { Write-Warning 'RegAsm reported an error; removing the owned COM keys directly.' }
            }
            if ((Get-RegistryValue $lm $handlerList $clsid) -eq $handlerName) { Remove-RegistryValue $lm $handlerList $clsid }
            $lm.DeleteSubKeyTree("$classes\CLSID\$clsid", $false)
            $lm.DeleteSubKeyTree("$classes\AppID\$($view.AppId)", $false)
            if ((Get-RegistryValue $lm "$classes\PDFPlusPlus.PreviewHandler\CLSID") -eq $clsid) {
                $lm.DeleteSubKeyTree("$classes\PDFPlusPlus.PreviewHandler", $false)
            }
        }
        finally { $lm.Dispose() }
    }
    foreach ($path in @($dll, $worker, $stateFile)) {
        if (Test-Path -LiteralPath $path -PathType Leaf) { Remove-Item -LiteralPath $path -Force }
    }
    if ((Test-Path -LiteralPath $install -PathType Container) -and -not (Get-ChildItem -LiteralPath $install -Force)) {
        Remove-Item -LiteralPath $install
    }
}
function Notify-Shell {
    if (-not ('PDFPlusPlusPreview.Shell' -as [type])) {
        Add-Type -Namespace PDFPlusPlusPreview -Name Shell -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("shell32.dll")]
public static extern void SHChangeNotify(int eventId, uint flags, System.IntPtr item1, System.IntPtr item2);
'@
    }
    [PDFPlusPlusPreview.Shell]::SHChangeNotify(0x08000000, 0, [IntPtr]::Zero, [IntPtr]::Zero)
}

$work = $null
try {
    $previous = Read-State
    if ($Uninstall) {
        if (-not $previous) { Write-Host 'PDF++ Preview Handler is not installed for this account.'; return }
        Close-PreviewCheck
        Remove-Installation $previous
        Notify-Shell
        Write-Host 'PDF++ Preview Handler removed; previous PDF preview associations restored where still owned.'
        return
    }

    if ($previous) { Close-PreviewCheck }
    elseif ((Test-Path -LiteralPath $dll) -or (Test-Path -LiteralPath $worker)) {
        throw "Preview files exist without a registration backup. Do not overwrite them; inspect $install first."
    }
    foreach ($view in $views) {
        if (-not (Test-Path -LiteralPath $view.RegAsm -PathType Leaf) -or -not (Test-Path -LiteralPath $view.Surrogate -PathType Leaf)) {
            throw 'The Windows .NET Framework 4.x COM registration tools or preview host are missing.'
        }
    }
    if (-not $WorkerPath) {
        Write-Host 'Building PDF++ read-only preview renderer...'
        Push-Location -LiteralPath $repo
        try {
            # Use Cargo's reported executable path, including any custom target directory.
            cargo build --locked --release -p pdfcraft-cli --bin pdfplusplus-preview-worker --no-default-features --features preview-worker --message-format=json-render-diagnostics |
                ForEach-Object {
                    $event = $_ | ConvertFrom-Json
                    if ($event.reason -eq 'compiler-artifact' -and $event.target.name -eq 'pdfplusplus-preview-worker' -and $event.executable) {
                        $WorkerPath = $event.executable
                    }
                    if ($event.reason -eq 'compiler-message' -and $event.message.rendered) { Write-Host $event.message.rendered }
                }
            if ($LASTEXITCODE -ne 0 -or -not $WorkerPath) { throw 'PDF++ preview worker build failed.' }
        }
        finally { Pop-Location }
    }
    $WorkerPath = (Resolve-Path -LiteralPath $WorkerPath).Path
    if ($WorkerPath -eq $worker) { throw "Pass a built worker outside the installation folder." }
    & (Join-Path $PSScriptRoot 'Test-Worker.ps1') -WorkerPath $WorkerPath
    $work = Join-Path ([IO.Path]::GetTempPath()) ('pdfplusplus-preview-' + [Guid]::NewGuid())
    [void](New-Item -ItemType Directory -Path $work)
    $buildDll = Join-Path $work 'PDF++Preview.dll'
    $csc = Join-Path $framework64 'csc.exe'
    Write-Host 'Compiling the native-host adapter (AnyCPU for 32-bit and 64-bit clients)...'
    & $csc /nologo /target:library /platform:anycpu /optimize+ "/out:$buildDll" /reference:System.dll /reference:System.Core.dll /reference:System.Drawing.dll /reference:System.Windows.Forms.dll /reference:Accessibility.dll (Join-Path $PSScriptRoot 'PreviewHandler.cs') (Join-Path $PSScriptRoot 'PreviewPane.cs')
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $buildDll -PathType Leaf)) { throw 'PDF++ preview adapter compilation failed.' }

    # All compilation and the renderer smoke test succeeded before changing existing associations.
    if (Get-Process -Name OUTLOOK -ErrorAction SilentlyContinue) { throw 'Close classic Outlook before installation.' }
    if ($previous) { Close-PreviewCheck; Remove-Installation $previous }

    # Register for this Windows user without changing UserChoice (the default PDF opener).
    # Cover extension, generic file-type association and current registered PDF ProgIDs.
    $progids = @(
        (Get-RegistryValue $cr '.pdf'),
        (Get-RegistryValue $cu 'SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.pdf\UserChoice' 'ProgId')
    ) | Where-Object { $_ -is [string] -and $_ -match '^(?:[A-Za-z0-9._+-]+|Applications\\[A-Za-z0-9._+ -]+\.exe)$' }
    $targets = @('.pdf', 'SystemFileAssociations\.pdf') + @($progids)
    $associations = @()
    foreach ($target in ($targets | Select-Object -Unique)) {
        $path = "$classes\$target\shellex\$category"
        $existing = $cu.OpenSubKey($path)
        $had = $false; $value = $null; $kind = 'String'
        if ($existing) {
            try {
                $had = $existing.GetValueNames() -contains ''
                if ($had) {
                    $kind = $existing.GetValueKind('').ToString()
                    if ($kind -notin 'String','ExpandString') { throw "Unexpected PDF preview association type at $path. Nothing changed." }
                    $value = $existing.GetValue('', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
                }
            }
            finally { $existing.Dispose() }
        }
        $associations += [pscustomobject]@{ Path = $path; HadValue = $had; Value = $value; Kind = $kind }
    }
    $state = [pscustomobject]@{ Sid = $identity.User.Value; Associations = $associations }
    [void](New-Item -ItemType Directory -Path $install -Force)
    # Persist the rollback snapshot before the first registry mutation.
    $state | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $stateFile -Encoding UTF8
    try {
        Copy-Item -LiteralPath $buildDll -Destination $dll -Force
        Copy-Item -LiteralPath $WorkerPath -Destination $worker -Force
        foreach ($view in $views) {
            & $view.RegAsm $dll /codebase /nologo | Out-Host
            if ($LASTEXITCODE -ne 0) { throw 'COM registration failed.' }
            $lm = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, $view.View)
            try {
                $class = "$classes\CLSID\$clsid"
                Set-RegistryValue $lm $class '' $handlerName
                Set-RegistryValue $lm $class 'DisplayName' $handlerName
                Set-RegistryValue $lm $class 'AppID' $view.AppId
                Set-RegistryValue $lm "$class\InprocServer32" 'ThreadingModel' 'Apartment'
                Set-RegistryValue $lm "$classes\AppID\$($view.AppId)" '' $handlerName
                Set-RegistryValue $lm "$classes\AppID\$($view.AppId)" 'DllSurrogate' $view.Surrogate
                Set-RegistryValue $lm "$classes\AppID\$($view.AppId)" 'PreferredServerBitness' $view.Bitness DWord
                Set-RegistryValue $lm $handlerList $clsid $handlerName
                # Do not set DisableLowILProcessIsolation or modify Office Trust Center settings.
            }
            finally { $lm.Dispose() }
        }
        foreach ($association in $state.Associations) { Set-RegistryValue $cu $association.Path '' $clsid }
        Notify-Shell
    }
    catch {
        $failure = $_
        try { Remove-Installation $state; Notify-Shell }
        catch { Write-Warning "Rollback failed; retain registration.json and retry -Uninstall: $_" }
        throw $failure
    }
    Write-Host "Installed PDF++ Preview Handler in $install"
    Write-Host 'Reopen classic Outlook and select a PDF attachment. In Explorer, toggle the Preview pane with Alt+P.'
    Write-Host 'If the old handler remains cached, sign out and back in. Default PDF opener and security policy are unchanged.'
}
finally {
    if ($work -and (Test-Path -LiteralPath $work)) { Remove-Item -LiteralPath $work -Recurse -Force }
    $cu.Dispose()
    $cr.Dispose()
}
