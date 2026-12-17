# PDF++ for Microsoft Word (Windows desktop)

Adds a single **Save as PDF++** fast command in Word's File menu (Backstage), requested immediately before Print. No separate ribbon tab. Does not replace or disable Adobe's integration. Word's native PDF exporter handles the current document, including unsaved edits, and the resulting PDF opens explicitly in PDF++.

## Install or update

Build PDF++ normally first. Close every Word window. From the repository root:

```powershell
.\integrations\word\Install.ps1
```

The installer resolves Word's actual STARTUP directory, generates a local macro-enabled template, adds the Backstage XML and existing PDF++ icon, and records the executable path in the current user's registry. No admin rights, cloud APIs, Rust rebuild or virtual printer needed. For a different build location, pass `-PdfPlusPlusPath 'C:\path\to\PDF++.exe'`.

Word may deny automation access to VBA projects under its existing Trust Center settings. The installer does not change these settings. Use the manual build path below if necessary; do not bypass organisational restrictions. Loading and running the template also remains subject to Word macro policies.

## Manual template build (if VBA project automation is blocked)

1. In desktop Word create a blank document and save it as a **Word Macro-Enabled Template (*.dotm)** in a temporary folder outside STARTUP, e.g. `PDFPlusPlus-source.dotm`.
2. In the VBA editor (Alt+F11), select that template's project (not Normal). Use File > Import File to import `integrations\word\ConvertToPDF.bas`. Save the template, then close Word completely.
3. Run `.\integrations\word\Install.ps1 -TemplatePath 'C:\path\to\PDFPlusPlus-source.dotm'`. This packages the Backstage XML without requiring programmatic access to VBA projects. The source template is not modified.


If Word COM startup or shutdown causes problems, supply the actual STARTUP directory as `-StartupPath 'C:\path\to\Word\STARTUP'` together with `-TemplatePath` (or `-Uninstall`). This skips Word automation entirely. Use the directory configured in Word, not the custom template directory. Close Word before running the installer.

The generated .dotm is intentionally built locally rather than committing an unreviewable VBA binary.

## Use

Open any editable Word document. Choose **File > Save as PDF++**. Choose a local or accessible network destination in the PDF Save As dialog. The suggested name is the document's base name plus .pdf; unsaved or URL-based documents default to Word's documents folder. Export uses print quality, headings as bookmarks, structure tags, and document content without tracked-change markup. PDF/A is off. Word's PDF engine determines what can be preserved, including document protection. Overwrites require confirmation. Cancellation leaves the document alone. The original Word file is not saved, renamed or modified by the export.

## Uninstall

Close Word and run:

```powershell
.\integrations\word\Install.ps1 -Uninstall
```

Removes only the PDF++ template and executable-path setting.

## Windows acceptance checks (not yet executed)

- Reopen Word: File menu contains Save as PDF++, near Print, without a new ribbon tab. Adobe command is unchanged.
- Export a saved .docx and .doc, including edits that have not been saved; compare contents with Word's native PDF export.
- Export an unsaved document, cancel a dialog, and decline an overwrite. Original document and existing PDF remain unchanged in the latter cases.
- Test paths with spaces and Unicode, and a network folder. Verify PDF++ opens even if another viewer is the default.
- Test no active document, missing executable, inaccessible output, and open/locked PDF.
- Repeat install and uninstall. Confirm no duplicate commands and no changes to Normal.dotm or security policies.
- Test the manual template path under normal macro policy.

Exact Backstage placement and callback behaviour must be verified in the target Word version. This integration is Windows-only; no Excel, PowerPoint or Explorer changes.

## References

- Microsoft Backstage fast command schema: https://learn.microsoft.com/en-us/openspecs/office_standards/ms-customui2/53f84b52-b990-4cfc-a792-7f21ba657085
- Office package relationship: https://learn.microsoft.com/en-us/openspecs/office_standards/ms-customui2/452a58ae-cb0a-4926-83f8-fb1cbaa6114c
- Word PDF export: https://learn.microsoft.com/en-us/office/vba/api/word.document.exportasfixedformat
