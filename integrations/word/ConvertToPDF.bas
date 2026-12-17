Attribute VB_Name = "PDFPlusPlusExport"
Option Explicit

' VBA7 is available in both 32- and 64-bit desktop Word 2010+.
Private Declare PtrSafe Function ShellExecuteW Lib "shell32.dll" ( _
    ByVal hwnd As LongPtr, ByVal operation As LongPtr, ByVal file As LongPtr, _
    ByVal parameters As LongPtr, ByVal directory As LongPtr, _
    ByVal showCommand As Long) As LongPtr

' RibbonX callback: export the active document, not this global template.
Public Sub PDFPlusPlusSaveAs(ByVal control As Office.IRibbonControl)
    Dim doc As Word.Document
    Dim fs As Object
    Dim exe As String, target As String, folder As String
    Dim dlg As Office.FileDialog
    Dim i As Long, pdfFilter As Long
    Dim exported As Boolean
    Dim args As String, launchResult As LongPtr

    On Error GoTo Failed
    If Application.Documents.Count = 0 Then
        MsgBox "Open a Word document first.", vbInformation, "PDF++"
        Exit Sub
    End If
    Set doc = Application.ActiveDocument
    Set fs = CreateObject("Scripting.FileSystemObject")
    exe = GetSetting("PDF++", "Word", "Executable", "")
    If Len(exe) = 0 Or Not fs.FileExists(exe) Then
        MsgBox "PDF++ could not be found. Run integrations\word\Install.ps1 again after building PDF++.", vbExclamation, "PDF++"
        Exit Sub
    End If

    folder = doc.Path
    ' SharePoint URL and unsaved documents need a local destination.
    If Len(folder) = 0 Or Not fs.FolderExists(folder) Then
        folder = Application.Options.DefaultFilePath(wdDocumentsPath)
    End If
    target = fs.BuildPath(folder, fs.GetBaseName(doc.Name) & ".pdf")

    Set dlg = Application.FileDialog(msoFileDialogSaveAs)
    For i = 1 To dlg.Filters.Count
        If LCase$(dlg.Filters(i).Extensions) = "*.pdf" Then
            pdfFilter = i
            Exit For
        End If
    Next i
    If pdfFilter = 0 Then
        MsgBox "Word's PDF save format is unavailable.", vbExclamation, "PDF++"
        Exit Sub
    End If
    With dlg
        .Title = "Save as PDF++"
        .FilterIndex = pdfFilter
        .InitialFileName = target
        If .Show <> -1 Then Exit Sub
        target = .SelectedItems(1)
        If .FilterIndex <> pdfFilter Then
            MsgBox "Select PDF as the file type.", vbInformation, "PDF++"
            Exit Sub
        End If
    End With
    ' Never Execute the Save As dialog: that would change the Word document.
    If LCase$(Right$(target, 4)) <> ".pdf" Then target = target & ".pdf"
    If Not fs.FolderExists(fs.GetParentFolderName(target)) Then
        MsgBox "Select an accessible local or network folder for the PDF.", vbExclamation, "PDF++"
        Exit Sub
    End If
    If fs.FileExists(target) Then
        If MsgBox("Replace the existing PDF?" & vbCrLf & target, _
                  vbQuestion Or vbYesNo Or vbDefaultButton2, "PDF++") <> vbYes Then Exit Sub
    End If

    doc.ExportAsFixedFormat OutputFileName:=target, _
        ExportFormat:=wdExportFormatPDF, OpenAfterExport:=False, _
        OptimizeFor:=wdExportOptimizeForPrint, Range:=wdExportAllDocument, _
        Item:=wdExportDocumentContent, IncludeDocProps:=True, _
        KeepIRM:=True, CreateBookmarks:=wdExportCreateHeadingBookmarks, _
        DocStructureTags:=True, BitmapMissingFonts:=True, UseISO19005_1:=False
    exported = True
    If Not fs.FileExists(target) Then Err.Raise vbObjectError + 1200, , "The exported PDF was not found."
    args = """" & target & """"
    launchResult = ShellExecuteW(0, 0, StrPtr(exe), StrPtr(args), 0, vbNormalFocus)
    If launchResult <= 32 Then Err.Raise vbObjectError + 1201, , "PDF++ launch failed (code " & CStr(launchResult) & ")."
    Exit Sub

Failed:
    If exported Then
        MsgBox "PDF export finished, but PDF++ could not open the file:" & vbCrLf & target & vbCrLf & Err.Description, vbExclamation, "PDF++"
    Else
        MsgBox "Could not save the PDF:" & vbCrLf & Err.Description, vbExclamation, "PDF++"
    End If
End Sub
