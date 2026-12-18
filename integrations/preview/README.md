# PDF++ Preview Handler (Windows)

An optional read-only preview handler for classic Outlook attachment previews and the Windows File Explorer preview pane. It does not change the default PDF opener, install Office add-ins, require Adobe, use Office macros or connect to Microsoft Graph.

## Install

Requirements: 64-bit Windows, Windows PowerShell 5.1 (64-bit), .NET Framework 4.8 or later (including its in-box C# compiler and COM registration tools), and the existing PDF++ Rust build prerequisites. Both 32-bit and 64-bit classic Outlook are intended to work on 64-bit Windows; new Outlook and web Outlook are not supported. On a managed PC the organisation may need to approve the unsigned local handler.

Close Outlook. In **Windows PowerShell run as administrator under the same Windows account you use for Outlook**:

```powershell
cd C:\Projects\PDFplusplus
git pull
.\integrations\preview\Install.ps1
```

The installer builds the opt-in worker with Cargo, runs the two-page binary pipe/raster smoke test, and compiles the AnyCPU COM adapter using the .NET Framework compiler. None of those steps modify the registry. Only after they pass does it copy the binaries to the protected Program Files folder `PDF++ Preview`, register the COM class in both registry views, and set the current user's PDF preview associations. The existing PDF default-app association (including UserChoice), Adobe installation, Word integration and Trust Center settings are left alone.

For building without elevation, first run in a regular PowerShell:
```powershell
cargo build --locked --release -p pdfcraft-cli --bin pdfplusplus-preview-worker --no-default-features --features preview-worker
.\integrations\preview\Test-Worker.ps1 -WorkerPath ".\target\release\pdfplusplus-preview-worker.exe"
```
Then run the elevated installer with `-WorkerPath` pointing to that existing absolute executable path. The smoke test runs again before registration. A custom target directory may change the path.

## Use

- Open classic Outlook and select a PDF attachment in the Reading Pane. If attachment preview is disabled by policy or settings, the handler cannot override that. The PDF++ Preview Handler should appear under File > Options > Trust Center > Trust Center Settings > Attachment Handling > Attachment and Document Previewers.
- In File Explorer, enable the Preview pane (Alt+P), then select a locally created PDF.
- Scroll through pages with the wheel or vertical scrollbar, drag to pan, or use the arrow keys, Page Up/Down, Home/End.
- Ctrl+wheel or Ctrl+plus/minus zooms; Ctrl+0 restores fit to width. The right-click menu also offers these controls. Horizontal scrollbar supports panning without dragging.
- Double-click/open the attachment as usual to use the full default viewer; the preview itself never edits, saves, or launches links or scripts.

If the old preview remains cached, sign out and back in. Windows attachment/security policies can prevent preview of some files; this installer does not override those policies or remove Mark of the Web. Re-run the installer if changing the default PDF application also changes the active preview association.

## Uninstall / update

Close Outlook and turn off Explorer preview (Alt+P). If preview processes are still running, close all preview windows and end the remaining Preview Handler Surrogate Host (prevhost.exe) in Task Manager before running the script. Re-run the install command for an update, or unregister with:

```powershell
.\integrations\preview\Install.ps1 -Uninstall
```

Use the original Windows account. The state file in the protected installation folder records existing per-user preview associations including whether a value existed. Uninstall restores those values only if PDF++ still owns the association; another application's more recent choice is preserved. A machine COM registration is required, but preview association changes are limited to this Windows account. If removal or rollback encounters an error, keep registration.json and retry removal; do not delete the folder manually.

## Implementation and limits

- `PreviewHandler.cs` implements the Windows streaming preview handler, site and window contracts. The managed adapter runs in dedicated 32-/64-bit system preview surrogates. It does not opt out of the system's default low-integrity preview isolation.
- `PreviewPane.cs` is a lightweight WinForms document surface with native scrollbars and keyboard shortcuts. The adapter is intentionally managed instead of Rust because the workspace forbids unsafe Rust; it provides COM/Win32 interop without adding unsafe Rust or a third-party package. No PDF parsing happens in the adapter.
- `pdfplusplus-preview-worker` is a separate Rust binary in the existing CLI package, built only when the preview-worker feature is enabled. It receives PDF bytes through standard input, returns page sizes, and rasterizes requested pages to bounded premultiplied BGRA bitmaps using the existing pdfcraft-render inspector and PageRenderer. It does not use the editing/session API, which can execute PDF actions. All document operations are read-only and no attachment is written to disk. There is no network or file-path request in the worker protocol.
- The pane renders only pages in view, caches nearby raster images, discards stale zoom results, and kills the worker on unload or after a 30-second pipe operation timeout. Window creation and resizing are deferred to the surrogate's message pump after the synchronous COM callbacks return. The host IStream is copied on a managed background thread through its COM wrapper, capped at 128 MiB; worker start, parsing, rendering and pipe cleanup are asynchronous. The loading pane gives up after 30 seconds, and at most two startup tasks per surrogate may remain in flight (a blocked COM read itself may not be interruptible). Limits: 10,000 pages, 4,096 pixels per raster side, 8 megapixels per raster, approximately 96 MiB cached pixel data. Large drawings can be zoomed, but resolution is limited by that raster cap; open PDF++ for unrestricted deep-zoom tiles and measurement.
- Password-protected, corrupt and over-limit files produce status messages rather than password dialogs. Render warnings are indicated; the preview is raster-only and does not support selecting/copying PDF text or exposing the full text layer to assistive technology. The scrollable document surface, context menu and shortcuts are keyboard-operable by design; live Windows accessibility checks remain required.
- Neither installation nor actual COM activation in Outlook/Explorer can be validated in a non-Windows environment. The installer smoke test checks the worker protocol and rendering, not Windows preview-host activation. Validate both Office bitnesses and security policy locally before distributing to other PCs.

Windows preview interface references:
- https://learn.microsoft.com/windows/win32/shell/preview-handlers
- https://learn.microsoft.com/windows/win32/shell/building-preview-handlers
- https://learn.microsoft.com/windows/win32/shell/how-to-register-a-preview-handler
- https://learn.microsoft.com/dotnet/framework/interop/registering-assemblies-with-com

## Acceptance checks (Windows)

1. Install; verify the worker smoke test reports two pages and the C# adapter compiles before registration.
2. Preview a one-page PDF in Explorer (freshly generated locally), then switch to a multi-page PDF with mixed page sizes. Scroll, resize, zoom, pan and fit; switch rapidly between PDFs and close the pane.
3. Repeat with a PDF attachment in classic Outlook; check returning to the email and switch through multiple attachments. Test Tab / Shift+Tab into and out of the pane and the keyboard scroll/zoom actions.
4. Test a large drawing, a corrupt PDF and a password-protected PDF; errors should remain in the preview pane, not crash the host. Reopen PDF++ normally and ensure the source PDF is not locked/modified.
5. Regression check for the host hang: with Explorer's preview pane open, select a PDF and immediately select another file or turn off the pane. Repeat in classic Outlook while an attachment is loading. Neither host should become Not Responding. Check that a stalled load shows a preview error after approximately 30 seconds and that switching away remains possible; confirm the preview worker exits when the preview unloads.
6. Check the worker and its surrogate run with the expected low integrity level on the target Windows installation; check native focus and screen reader navigation.
7. Uninstall; check the previous preview handler returns and the default PDF opener remains unchanged.
