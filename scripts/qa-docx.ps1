<#
.SYNOPSIS
    QA pipeline for the Uzlastirma DOCX templates and PDF output.

.DESCRIPTION
    1. Generates representative DOCX samples from the Rust service
       (crates/documents/examples/qa_docs.rs) into <QaDir>\docx.
    2. Converts every DOCX to PDF through Microsoft Word COM automation,
       fully hidden: Documents.Open(ReadOnly) + ExportAsFixedFormat(PDF).
    3. Renders every PDF page to PNG for visual inspection. Uses pdftoppm
       (poppler / MiKTeX) when available, otherwise the built-in
       Windows.Data.Pdf WinRT API through Windows PowerShell 5.1
       (scripts\pdf-to-png.ps1).
    4. Writes <QaDir>\qa-summary.txt with every step's result.

    Microsoft Word is NOT required to generate the DOCX samples, but it is
    required for the QA PDF conversion (LibreOffice is not used here; the
    app's own LibreOffice-first + Word fallback converter can be exercised
    with -WithConverter).

.PARAMETER QaDir
    Output folder. Default: <repo>\target\qa

.PARAMETER SkipGenerate
    Reuse the existing DOCX files in <QaDir>\docx instead of running cargo.

.PARAMETER SkipPdf
    Skip the Word COM conversion and go straight to rendering existing PDFs.

.PARAMETER NoRender
    Do not render PDF pages to PNG.

.PARAMETER Converter
    Also run the app's own PDF converter (LibreOfficePdfConverter, persistent
    hidden Word COM helper fallback) over all generated DOCX into
    <QaDir>\converter-pdf. The script then checks that every expected PDF
    starts with %PDF- and that the converter left no WINWORD.EXE behind.

.PARAMETER Renderer
    auto (default), pdftoppm, winrt or none.

.PARAMETER Dpi
    Resolution passed to pdftoppm (default 110). Windows.Data.Pdf renders at
    its native 96-DPI page size.

.EXAMPLE
    .\scripts\qa-docx.ps1
    .\scripts\qa-docx.ps1 -WithConverter -Dpi 130
    .\scripts\qa-docx.ps1 -SkipGenerate -Renderer winrt
#>
[CmdletBinding()]
param(
    [string]$QaDir = '',
    [switch]$SkipGenerate,
    [switch]$SkipPdf,
    [switch]$NoRender,
    [switch]$WithConverter,
    [ValidateSet('auto', 'pdftoppm', 'winrt', 'none')]
    [string]$Renderer = 'auto',
    [int]$Dpi = 110
)

# Windows PowerShell 5.1 (Desktop) can stall inside Word's ExportAsFixedFormat
# while other hidden Word automations are running; PowerShell 7 on the same
# machine stays responsive. When started from Windows PowerShell and pwsh 7 is
# installed, re-run the identical invocation under pwsh.
if ($PSVersionTable.PSEdition -ne 'Core') {
    $pwsh = Get-Command pwsh -ErrorAction SilentlyContinue
    if ($pwsh) {
        $forward = @('-NoLogo', '-NoProfile', '-File', $PSCommandPath)
        foreach ($entry in $PSBoundParameters.GetEnumerator()) {
            if ($entry.Value -is [switch]) {
                if ($entry.Value.IsPresent) { $forward += ('-' + $entry.Key) }
            } else {
                $forward += ('-' + $entry.Key)
                $forward += [string]$entry.Value
            }
        }
        Write-Host 'Windows PowerShell 5.1 detected; re-running the QA script under PowerShell 7 (pwsh).'
        & $pwsh.Source @forward
        exit $LASTEXITCODE
    }
}

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($QaDir)) { $QaDir = Join-Path $root 'target\qa' }
$QaDir = [IO.Path]::GetFullPath($QaDir)
$docxDir = Join-Path $QaDir 'docx'
$pdfDir = Join-Path $QaDir 'pdf'
$pngDir = Join-Path $QaDir 'png'
$converterDir = Join-Path $QaDir 'converter-pdf'
$summaryPath = Join-Path $QaDir 'qa-summary.txt'

$notes = New-Object System.Collections.Generic.List[string]
$failures = 0
$wordVersion = 'not detected'
$wordMissing = $false
$rendererUsed = 'none'

function Add-Note([string]$Text) {
    $script:notes.Add($Text) | Out-Null
    Write-Host $Text
}

function Resolve-Cargo {
    $cmd = Get-Command cargo -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $candidate = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
    if (Test-Path -LiteralPath $candidate) { return $candidate }
    throw 'cargo not found. Add %USERPROFILE%\.cargo\bin to PATH.'
}

function Get-PdfPageCount([string]$Path) {
    $pdfinfo = Get-Command pdfinfo -ErrorAction SilentlyContinue
    if (-not $pdfinfo) { return $null }
    $lines = & $pdfinfo.Source $Path 2>$null
    foreach ($line in $lines) {
        if ($line -match '^Pages:\s+(\d+)') { return [int]$Matches[1] }
    }
    return $null
}

function Test-PdfHeader([string]$Path) {
    $fs = [IO.File]::OpenRead($Path)
    try {
        $head = New-Object byte[] 5
        $read = $fs.Read($head, 0, 5)
    } finally {
        $fs.Dispose()
    }
    if ($read -ne 5) { return $false }
    return ([Text.Encoding]::ASCII.GetString($head) -eq '%PDF-')
}

New-Item -ItemType Directory -Force -Path $QaDir | Out-Null
Add-Note ("QA output directory: {0}" -f $QaDir)

# ---------------------------------------------------------------------------
# 1) DOCX generation (Rust service through the qa_docs example)
# ---------------------------------------------------------------------------
if (-not $SkipGenerate) {
    $cargo = Resolve-Cargo
    if (Test-Path -LiteralPath $docxDir) { Remove-Item -LiteralPath $docxDir -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $docxDir | Out-Null
    $genArgs = @('run', '-p', 'uzlastirma-documents', '--example', 'qa_docs', '--', $docxDir)
    if ($WithConverter) {
        if (Test-Path -LiteralPath $converterDir) { Remove-Item -LiteralPath $converterDir -Recurse -Force }
        New-Item -ItemType Directory -Force -Path $converterDir | Out-Null
        $genArgs += @('--convert', $converterDir)
    }
    Add-Note ("Generating DOCX samples: cargo {0}" -f ($genArgs -join ' '))
    $winwordBeforeConverter = if ($WithConverter) { @(Get-Process -Name WINWORD -ErrorAction SilentlyContinue).Count } else { 0 }
    Push-Location $root
    try {
        & $cargo @genArgs
        $genExit = $LASTEXITCODE
    } finally {
        Pop-Location
    }
    if ($genExit -ne 0) {
        $failures++
        Add-Note ("FAIL: DOCX generation exited with code {0}" -f $genExit)
    }
    if ($WithConverter) {
        # The app converter (LibreOfficePdfConverter: LibreOffice first, persistent
        # hidden Word COM helper fallback) ran inside the qa_docs process above and
        # called shutdown() before exiting. Verify its PDFs and that it left no
        # hidden WINWORD.EXE behind.
        $converterPdfs = @(Get-ChildItem -LiteralPath $converterDir -Filter '*.pdf' -File -ErrorAction SilentlyContinue)
        $converterInvalid = @($converterPdfs | Where-Object { -not (Test-PdfHeader $_.FullName) })
        $expectedPdfs = @(Get-ChildItem -LiteralPath $docxDir -Filter '*.docx' -File -ErrorAction SilentlyContinue).Count
        if ($genExit -eq 0 -and $converterPdfs.Count -eq $expectedPdfs -and $converterPdfs.Count -gt 0 -and $converterInvalid.Count -eq 0) {
            Add-Note ("CONVERTER CHECK: {0}/{0} PDF produced by the app converter, all start with %PDF-." -f $converterPdfs.Count)
        } else {
            $failures++
            Add-Note ("CONVERTER CHECK FAIL: {0}/{1} PDF present, {2} without %PDF- header (see converter output above)." -f $converterPdfs.Count, $expectedPdfs, $converterInvalid.Count)
        }
        $winwordAfterConverter = @(Get-Process -Name WINWORD -ErrorAction SilentlyContinue).Count
        $converterWait = [DateTime]::UtcNow.AddSeconds(6)
        while ($winwordAfterConverter -gt $winwordBeforeConverter -and [DateTime]::UtcNow -lt $converterWait) {
            Start-Sleep -Milliseconds 200
            $winwordAfterConverter = @(Get-Process -Name WINWORD -ErrorAction SilentlyContinue).Count
        }
        if ($winwordAfterConverter -gt $winwordBeforeConverter) {
            $failures++
            Add-Note ("CONVERTER WINWORD FAIL: before={0}, after={1} - hidden Word left behind by the app converter." -f $winwordBeforeConverter, $winwordAfterConverter)
        } else {
            Add-Note ("CONVERTER WINWORD OK: before={0}, after={1} - no leftover WINWORD.EXE from the app converter." -f $winwordBeforeConverter, $winwordAfterConverter)
        }
    }
} else {
    Add-Note 'DOCX generation skipped (-SkipGenerate).'
    if ($WithConverter) { Add-Note 'Note: -WithConverter is ignored together with -SkipGenerate.' }
}

if (-not (Test-Path -LiteralPath $docxDir)) {
    Add-Note ("FAIL: DOCX directory not found: {0}" -f $docxDir)
    exit 1
}
$docxFiles = @(Get-ChildItem -LiteralPath $docxDir -Filter '*.docx' -File | Sort-Object Name)
if ($docxFiles.Count -eq 0) {
    Add-Note ("FAIL: no DOCX files in {0}" -f $docxDir)
    exit 1
}
Add-Note ("DOCX files: {0}" -f $docxFiles.Count)

# ---------------------------------------------------------------------------
# 2) DOCX -> PDF through Microsoft Word COM (hidden, ReadOnly, ExportAsFixedFormat)
# ---------------------------------------------------------------------------
if (-not $SkipPdf) {
    if (Test-Path -LiteralPath $pdfDir) { Remove-Item -LiteralPath $pdfDir -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $pdfDir | Out-Null
    $winwordBefore = @(Get-Process -Name WINWORD -ErrorAction SilentlyContinue).Count
    $word = $null
    $wordMutex = $null
    $wordLockTaken = $false
    try {
        # Word COM automation is unstable with several hidden instances running
        # at once. The app's Word fallback (pdf.rs) uses the same session mutex,
        # so QA conversions queue behind app/test conversions instead of failing.
        try {
            $wordMutex = New-Object System.Threading.Mutex($false, 'Local\UzlastirmaWordPdfExport')
            try {
                $wordLockTaken = $wordMutex.WaitOne(180000)
            } catch [System.Threading.AbandonedMutexException] {
                $wordLockTaken = $true
            }
        } catch {
            $wordMutex = $null
        }
        if ($null -ne $wordMutex -and -not $wordLockTaken) {
            $wordMissing = $true
            Add-Note 'WORD BUSY: timed out after 180s waiting for the shared Word export lock; DOCX->PDF skipped.'
        } else {
            try {
                $word = New-Object -ComObject Word.Application
                $wordVersion = [string]$word.Version
                $word.Visible = $false
                $word.DisplayAlerts = 0
                try { $word.ScreenUpdating = $false } catch { }
                try { $word.AutomationSecurity = 3 } catch { }   # msoAutomationSecurityForceDisable
                Add-Note ("Microsoft Word COM {0} (hidden; Documents.Open ReadOnly; ExportAsFixedFormat PDF)" -f $wordVersion)
                foreach ($docx in $docxFiles) {
                    $stem = [IO.Path]::GetFileNameWithoutExtension($docx.Name)
                    $pdfPath = Join-Path $pdfDir ($stem + '.pdf')
                    $doc = $null
                    try {
                        if (Test-Path -LiteralPath $pdfPath) { Remove-Item -LiteralPath $pdfPath -Force }
                        # Open(FileName, ConfirmConversions, ReadOnly, AddToRecentFiles)
                        $doc = $word.Documents.Open($docx.FullName, $false, $true, $false)
                        if ($null -eq $doc) { throw 'Documents.Open returned null' }
                        # ExportAsFixedFormat(OutputFileName, wdFormatPDF=17, OpenAfterExport, OptimizeFor=print)
                        $doc.ExportAsFixedFormat($pdfPath, 17, $false, 0)
                        if (-not (Test-Path -LiteralPath $pdfPath)) { throw 'PDF output missing after ExportAsFixedFormat' }
                        if (-not (Test-PdfHeader $pdfPath)) { throw 'Output file is not a PDF (missing %PDF- header)' }
                        $size = (Get-Item -LiteralPath $pdfPath).Length
                        $pages = Get-PdfPageCount $pdfPath
                        $pageText = ''
                        if ($null -ne $pages) { $pageText = ", $pages page(s)" }
                        Add-Note ("PDF OK   {0} -> {1} ({2} bytes{3})" -f $docx.Name, (Split-Path -Leaf $pdfPath), $size, $pageText)
                    } catch {
                        $failures++
                        Add-Note ("PDF FAIL {0}: {1}" -f $docx.Name, $_.Exception.Message)
                    } finally {
                        if ($null -ne $doc) {
                            try { $doc.Close(0) } catch { }
                            try { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($doc) } catch { }
                        }
                    }
                }
            } catch {
                $wordMissing = $true
                Add-Note ("WORD UNAVAILABLE: Microsoft Word COM could not be started: {0}" -f $_.Exception.Message)
                Add-Note 'DOCX->PDF skipped. Install Microsoft Word (or use LibreOffice) to produce PDFs; the DOCX samples remain valid.'
            } finally {
                if ($null -ne $word) {
                    # Quit() must stay argument-less: Quit(0) triggers a PSReference error
                    # through PowerShell COM late binding and leaves WINWORD.EXE running.
                    try { $word.Quit() } catch { }
                    try { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($word) } catch { }
                }
                [GC]::Collect()
                [GC]::WaitForPendingFinalizers()
            }
        }
    } finally {
        if ($null -ne $wordMutex) {
            if ($wordLockTaken) { try { $wordMutex.ReleaseMutex() } catch { } }
            try { $wordMutex.Dispose() } catch { }
        }
    }
    Start-Sleep -Milliseconds 500
    $winwordAfter = @(Get-Process -Name WINWORD -ErrorAction SilentlyContinue).Count
    Add-Note ("WINWORD.EXE check: before={0}, after={1}" -f $winwordBefore, $winwordAfter)
    if ($winwordAfter -gt $winwordBefore) {
        Add-Note ("WINWORD WARNING: {0} extra WINWORD.EXE process(es) visible after export (may belong to another automation)." -f ($winwordAfter - $winwordBefore))
    }
} else {
    Add-Note 'PDF step skipped (-SkipPdf).'
}

# ---------------------------------------------------------------------------
# 3) PDF pages -> PNG for visual inspection
# ---------------------------------------------------------------------------
$pdfFiles = @()
if (Test-Path -LiteralPath $pdfDir) {
    $pdfFiles = @(Get-ChildItem -LiteralPath $pdfDir -Filter '*.pdf' -File | Sort-Object Name)
}

# Unresolved $Token residue check on the rendered PDF text (optional: needs pdftotext).
if ($pdfFiles.Count -gt 0) {
    $pdftotextCmd = Get-Command pdftotext -ErrorAction SilentlyContinue
    if (-not $pdftotextCmd) {
        Add-Note 'TOKEN SCAN skipped: pdftotext was not found on PATH.'
    } else {
        foreach ($pdf in $pdfFiles) {
            $pdfText = (& $pdftotextCmd.Source -layout $pdf.FullName - 2>$null) -join "`n"
            if ($LASTEXITCODE -ne 0) {
                Add-Note ("TOKEN SCAN skipped {0}: pdftotext exited with code {1}" -f $pdf.Name, $LASTEXITCODE)
                continue
            }
            $tokenMatches = [regex]::Matches($pdfText, '\$\s*[A-Za-z][A-Za-z0-9_]*')
            if ($tokenMatches.Count -gt 0) {
                $failures++
                $tokenSamples = ($tokenMatches | Select-Object -First 3 | ForEach-Object { $_.Value }) -join ', '
                Add-Note ("TOKEN FAIL {0}: {1} unresolved token pattern(s): {2}" -f $pdf.Name, $tokenMatches.Count, $tokenSamples)
            } else {
                Add-Note ("TOKEN OK   {0}: no `$Token residue" -f $pdf.Name)
            }
        }
    }
}

if ($NoRender) {
    Add-Note 'PNG rendering skipped (-NoRender).'
} elseif ($SkipPdf) {
    if ($pdfFiles.Count -gt 0) {
        # fall through to rendering existing PDFs
    } else {
        Add-Note 'PNG rendering skipped: no PDF files available.'
    }
}

if (-not $NoRender -and $pdfFiles.Count -gt 0 -and $Renderer -ne 'none') {
    $pdftoppm = Get-Command pdftoppm -ErrorAction SilentlyContinue
    $winrtScript = Join-Path $PSScriptRoot 'pdf-to-png.ps1'
    $winPs = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    $chosen = $null
    switch ($Renderer) {
        'pdftoppm' {
            if ($pdftoppm) { $chosen = 'pdftoppm' }
            else { Add-Note 'RENDERER UNAVAILABLE: pdftoppm was not found on PATH.' }
        }
        'winrt' {
            if ((Test-Path -LiteralPath $winPs) -and (Test-Path -LiteralPath $winrtScript)) { $chosen = 'winrt' }
            else { Add-Note 'RENDERER UNAVAILABLE: Windows.Data.Pdf needs Windows PowerShell 5.1 and scripts\pdf-to-png.ps1.' }
        }
        default {
            if ($pdftoppm) { $chosen = 'pdftoppm' }
            elseif ((Test-Path -LiteralPath $winPs) -and (Test-Path -LiteralPath $winrtScript)) { $chosen = 'winrt' }
        }
    }
    if ($null -eq $chosen) {
        Add-Note 'No PDF renderer available (pdftoppm / Windows.Data.Pdf); PNGs were not generated. PDFs are still usable.'
    } else {
        $rendererUsed = $chosen
        if (Test-Path -LiteralPath $pngDir) { Remove-Item -LiteralPath $pngDir -Recurse -Force }
        New-Item -ItemType Directory -Force -Path $pngDir | Out-Null
        if ($chosen -eq 'pdftoppm') {
            Add-Note ("Rendering PDF pages to PNG with pdftoppm (DPI {0})" -f $Dpi)
        } else {
            Add-Note 'Rendering PDF pages to PNG with Windows.Data.Pdf (Windows PowerShell 5.1, native 96 DPI)'
        }
        foreach ($pdf in $pdfFiles) {
            $stem = [IO.Path]::GetFileNameWithoutExtension($pdf.Name)
            try {
                if ($chosen -eq 'pdftoppm') {
                    $target = Join-Path $pngDir $stem
                    & $pdftoppm.Source -r $Dpi -png $pdf.FullName $target 2>$null
                    if ($LASTEXITCODE -ne 0) { throw "pdftoppm exited with code $LASTEXITCODE" }
                } else {
                    & $winPs -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $winrtScript -PdfPath $pdf.FullName -OutDir $pngDir -Prefix $stem -Dpi $Dpi
                    if ($LASTEXITCODE -ne 0) { throw "Windows.Data.Pdf renderer exited with code $LASTEXITCODE" }
                }
                $images = @(Get-ChildItem -LiteralPath $pngDir -Filter ($stem + '-*.png') -File | Sort-Object Name)
                if ($images.Count -eq 0) { throw 'No PNG files were produced' }
                Add-Note ("PNG OK   {0}: {1} page image(s)" -f $stem, $images.Count)
            } catch {
                $failures++
                Add-Note ("PNG FAIL {0}: {1}" -f $pdf.Name, $_.Exception.Message)
            }
        }
    }
} elseif (-not $NoRender -and $Renderer -eq 'none') {
    Add-Note 'PNG rendering skipped (Renderer=none).'
} elseif (-not $NoRender -and $pdfFiles.Count -eq 0 -and -not $SkipPdf -and -not $wordMissing) {
    Add-Note 'PNG rendering skipped: no PDF files were produced.'
}

# ---------------------------------------------------------------------------
# 4) Temporary stage leftovers + summary + exit code
# ---------------------------------------------------------------------------
$stageLeftovers = @(Get-ChildItem -LiteralPath $QaDir -Recurse -Force -ErrorAction SilentlyContinue |
    Where-Object { $_.Name -like '.uzlastirma-*' -or $_.Name -eq 'word-export.ps1' })
if ($stageLeftovers.Count -gt 0) {
    $failures++
    $leftoverNames = ($stageLeftovers | ForEach-Object { $_.FullName }) -join '; '
    Add-Note ("CLEANUP FAIL: leftover temporary item(s): {0}" -f $leftoverNames)
} else {
    Add-Note 'CLEANUP OK: no .uzlastirma-* or word-export.ps1 leftovers under QaDir.'
}

$summary = New-Object System.Collections.Generic.List[string]
$summary.Add(("Uzlastirma DOCX/PDF QA - {0}" -f (Get-Date -Format 'yyyy-MM-dd HH:mm:ss')))
$summary.Add(("QaDir: {0}" -f $QaDir))
$summary.Add(("Word COM: {0}" -f $wordVersion))
$summary.Add(("Renderer: {0}" -f $rendererUsed))
$summary.Add(("Failures: {0}" -f $failures))
$summary.Add('')
foreach ($note in $notes) { $summary.Add($note) }
$utf8 = New-Object System.Text.UTF8Encoding($false)
[IO.File]::WriteAllLines($summaryPath, $summary.ToArray(), $utf8)
Write-Host ''
Write-Host ("Summary written: {0}" -f $summaryPath)
Write-Host ("Failures: {0}" -f $failures)

if ($failures -gt 0) { exit 1 }
if ($wordMissing) { exit 2 }
exit 0
