# Renders every page of a PDF to PNG using the built-in Windows.Data.Pdf WinRT API.
# Requires Windows PowerShell 5.1 (Desktop edition); PowerShell 7 does not project
# WinRT types without extra packages. scripts\qa-docx.ps1 invokes this script with
# powershell.exe when pdftoppm/pdfium is not installed. Pages are rendered at
# Windows.Data.Pdf's native 96-DPI size (e.g. 794x1122 px for A4).
#
# Usage (from Windows PowerShell 5.1):
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\pdf-to-png.ps1 `
#       -PdfPath <file.pdf> -OutDir <dir> -Prefix <stem> [-Dpi 110]
param(
    [Parameter(Mandatory = $true)][string]$PdfPath,
    [Parameter(Mandatory = $true)][string]$OutDir,
    [Parameter(Mandatory = $true)][string]$Prefix,
    [int]$Dpi = 110
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

if ($PSVersionTable.PSEdition -ne 'Desktop') {
    [Console]::Error.WriteLine('Windows.Data.Pdf requires Windows PowerShell 5.1 (Desktop edition).')
    exit 1
}
if (-not (Test-Path -LiteralPath $PdfPath -PathType Leaf)) {
    [Console]::Error.WriteLine("PDF not found: $PdfPath")
    exit 1
}
if ($Dpi -lt 48 -or $Dpi -gt 600) {
    [Console]::Error.WriteLine("Dpi must be between 48 and 600 (got $Dpi).")
    exit 1
}

$PdfPath = (Resolve-Path -LiteralPath $PdfPath).ProviderPath
if (-not (Test-Path -LiteralPath $OutDir)) {
    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
}
$OutDir = (Resolve-Path -LiteralPath $OutDir).ProviderPath

try {
    Add-Type -AssemblyName System.Runtime.WindowsRuntime
    $null = [Windows.Storage.StorageFile, Windows.Storage, ContentType = WindowsRuntime]
    $null = [Windows.Data.Pdf.PdfDocument, Windows.Data.Pdf, ContentType = WindowsRuntime]
    $null = [Windows.Storage.Streams.InMemoryRandomAccessStream, Windows.Storage.Streams, ContentType = WindowsRuntime]
    $null = [Windows.Storage.Streams.DataReader, Windows.Storage.Streams, ContentType = WindowsRuntime]

    $asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
        $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and
        $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
    })[0]
    $asTaskAction = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
        $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and
        $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncAction'
    })[0]

    function Await-Result($WinRtOperation, [Type]$ResultType) {
        $asTask = $asTaskGeneric.MakeGenericMethod($ResultType)
        $netTask = $asTask.Invoke($null, @($WinRtOperation))
        $netTask.Wait(-1) | Out-Null
        $netTask.Result
    }
    function Await-Action($WinRtAction) {
        $netTask = $asTaskAction.Invoke($null, @($WinRtAction))
        $netTask.Wait(-1) | Out-Null
    }

    $storageFile = Await-Result ([Windows.Storage.StorageFile]::GetFileFromPathAsync($PdfPath)) ([Windows.Storage.StorageFile])
    $pdfDocument = Await-Result ([Windows.Data.Pdf.PdfDocument]::LoadFromFileAsync($storageFile)) ([Windows.Data.Pdf.PdfDocument])
    $pageCount = [int]$pdfDocument.PageCount
    if ($pageCount -le 0) { throw 'PDF has no pages.' }

    for ($index = 0; $index -lt $pageCount; $index++) {
        $page = $pdfDocument.GetPage([uint32]$index)
        $stream = [Windows.Storage.Streams.InMemoryRandomAccessStream, Windows.Storage.Streams, ContentType = WindowsRuntime]::new()
        try {
            # RenderToStreamAsync writes PNG bytes. The overload with
            # PdfPageRenderOptions is not reachable from Windows PowerShell, so
            # pages stay at their native 96-DPI size.
            Await-Action ($page.RenderToStreamAsync($stream))
            $stream.Seek(0)
            $size = [uint32]$stream.Size
            if ($size -lt 8) { throw "Page $($index + 1) produced no image data." }
            $reader = [Windows.Storage.Streams.DataReader, Windows.Storage.Streams, ContentType = WindowsRuntime]::new($stream.GetInputStreamAt(0))
            try {
                $null = Await-Result ($reader.LoadAsync($size)) ([uint32])
                $bytes = New-Object byte[] $size
                $reader.ReadBytes($bytes)
            } finally {
                try { $reader.Dispose() } catch { }
            }
            if ($bytes[0] -ne 0x89 -or $bytes[1] -ne 0x50 -or $bytes[2] -ne 0x4E -or $bytes[3] -ne 0x47) {
                throw "Page $($index + 1) did not produce PNG data."
            }
            $outFile = Join-Path $OutDir ("{0}-{1}.png" -f $Prefix, ($index + 1))
            [System.IO.File]::WriteAllBytes($outFile, $bytes)
        } finally {
            try { $page.Dispose() } catch { }
            try { $stream.Dispose() } catch { }
        }
    }
    Write-Output ("PNG OK {0}: {1} page(s) -> {2}" -f $Prefix, $pageCount, $OutDir)
    exit 0
} catch {
    [Console]::Error.WriteLine('Windows.Data.Pdf render failed: ' + $_.Exception.Message)
    exit 1
}
