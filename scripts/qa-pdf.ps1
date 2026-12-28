#requires -Version 5.1
<#
  11 belge ve 5 farklı taraf sayısındaki raporu karşılaştırır.
  Windows PowerShell 5.1 ve pdftoppm (Poppler) gerekir.
  Word yalnız -Yenile ile açılır. Çalışan bir Word varsa yenileme durur.
#>
[CmdletBinding()]
param(
    [string]$Exe = '',
    [string]$Out = '',
    [switch]$Yenile,
    [string]$WordInput = '',
    [string]$WordOutput = ''
)

function Export-Word([IO.FileInfo[]]$Documents, [string]$Directory) {
    $mutex = [Threading.Mutex]::new($false, 'Local\UzlastirmaWordPdfExport')
    $locked = $false
    $word = $null
    $owned = $false
    try {
        try { $locked = $mutex.WaitOne([TimeSpan]::FromSeconds(60)) }
        catch [Threading.AbandonedMutexException] { $locked = $true }
        if (-not $locked) { throw 'Word PDF denetimi için ayrılan süre aşıldı.' }
        if (Get-Process WINWORD -ErrorAction SilentlyContinue) {
            throw 'Word açık. Başvuru görüntülerini yenilemek için Word kapalıyken tekrar çalıştırın.'
        }
        $word = New-Object -ComObject Word.Application
        $instances = @(Get-CimInstance Win32_Process -Filter "Name='WINWORD.EXE'" |
            Where-Object { $_.CommandLine -match '(?i)[-/]Embedding\b' })
        $owned = $instances.Count -eq 1 -and $word.UserControl -eq $false
        if (-not $owned) { throw 'Denetim için Word süreci ayrılamadı.' }
        $word.AutomationSecurity = 3
        $word.DisplayAlerts = 0
        $word.Visible = $false
        foreach ($file in $Documents) {
            $document = $null
            try {
                $document = $word.Documents.Open($file.FullName, $false, $true, $false)
                $document.ExportAsFixedFormat((Join-Path $Directory ($file.BaseName + '.pdf')), 17, $false, 0)
            } finally {
                if ($document) {
                    try { $document.Close(0) } catch {}
                    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($document)
                }
            }
        }
        Write-Host "Word $($word.Version) ile $($Documents.Count) PDF üretildi."
    } finally {
        if ($word) {
            try { if ($owned) { $word.Quit() } } catch {}
            [void][Runtime.InteropServices.Marshal]::ReleaseComObject($word)
        }
        if ($locked) { $mutex.ReleaseMutex() }
        $mutex.Dispose()
    }
}

$ErrorActionPreference = 'Stop'
if ($WordInput) {
    if (-not $WordOutput) { throw 'Word çıktı klasörü gerekli.' }
    Export-Word @(Get-ChildItem -LiteralPath $WordInput -Filter '*.docx' | Sort-Object Name) $WordOutput
    return
}
if ($PSVersionTable.PSEdition -ne 'Desktop') { throw 'Bu betiği Windows PowerShell 5.1 ile çalıştırın.' }
$root = Split-Path -Parent $PSScriptRoot
if (-not $Exe) { $Exe = Join-Path $root 'target\release\Uzlastirma.exe' }
if (-not $Out) { $Out = Join-Path $root 'target\qa-pdf' }
$exePath = (Resolve-Path -LiteralPath $Exe).Path
$outPath = [IO.Path]::GetFullPath($Out)
$reference = Join-Path $PSScriptRoot 'qa-pdf-referans'
$pdftoppm = (Get-Command pdftoppm -ErrorAction Stop).Source
if (-not $Yenile -and -not (Test-Path -LiteralPath $reference)) {
    throw 'Word referansları bulunamadı. Word kurulu bir makinede -Yenile ile oluşturun.'
}
$run = Join-Path $outPath ([guid]::NewGuid().ToString('N'))
$docxDir = Join-Path $run 'docx'
$workerDir = Join-Path $run 'motor'
$wordDir = Join-Path $run 'word'
$imageDir = Join-Path $run 'png'
New-Item -ItemType Directory -Path $docxDir, $workerDir, $wordDir, $imageDir -Force | Out-Null

Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;

public static class PdfQa {
    static bool[] Ink(string file, out int width, out int height) {
        using (var image = new Bitmap(file)) {
            width = image.Width;
            height = image.Height;
            var ink = new bool[width * height];
            var rect = new Rectangle(0, 0, width, height);
            using (var bitmap = image.Clone(rect, PixelFormat.Format32bppArgb)) {
                var data = bitmap.LockBits(rect, ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
                try {
                    var row = new byte[width * 4];
                    for (int y = 0; y < height; y++) {
                        Marshal.Copy(IntPtr.Add(data.Scan0, y * data.Stride), row, 0, row.Length);
                        for (int x = 0; x < width; x++) {
                            int i = x * 4;
                            ink[y * width + x] = (29 * row[i] + 150 * row[i + 1] + 77 * row[i + 2]) < 200 * 256;
                        }
                    }
                } finally { bitmap.UnlockBits(data); }
            }
            return ink;
        }
    }

    public static void SaveMask(string input, string output) {
        int width, height;
        var ink = Ink(input, out width, out height);
        using (var bitmap = new Bitmap(width, height, PixelFormat.Format1bppIndexed)) {
            bitmap.SetResolution(110, 110);
            var palette = bitmap.Palette;
            palette.Entries[0] = Color.Black;
            palette.Entries[1] = Color.White;
            bitmap.Palette = palette;
            var data = bitmap.LockBits(new Rectangle(0, 0, width, height), ImageLockMode.WriteOnly, PixelFormat.Format1bppIndexed);
            try {
                var row = new byte[Math.Abs(data.Stride)];
                for (int y = 0; y < height; y++) {
                    Array.Clear(row, 0, row.Length);
                    for (int x = 0; x < width; x++) {
                        if (!ink[y * width + x]) row[x >> 3] |= (byte)(128 >> (x & 7));
                    }
                    Marshal.Copy(row, 0, IntPtr.Add(data.Scan0, y * data.Stride), row.Length);
                }
            } finally { bitmap.UnlockBits(data); }
            bitmap.Save(output, ImageFormat.Png);
        }
    }

    public static double[] Compare(string reference, string candidate) {
        int width, height, otherWidth, otherHeight;
        var left = Ink(reference, out width, out height);
        var right = Ink(candidate, out otherWidth, out otherHeight);
        if (width != otherWidth || height != otherHeight)
            throw new ArgumentException(string.Format("Sayfa boyutu {0}x{1}, beklenen {2}x{3}.", otherWidth, otherHeight, width, height));
        return new double[] { Overlap(left, right, width, height), Overlap(right, left, width, height) };
    }

    static double Overlap(bool[] source, bool[] target, int width, int height) {
        int count = 0, hit = 0;
        for (int y = 0; y < height; y++)
            for (int x = 0; x < width; x++) {
                int center = y * width + x;
                if (!source[center]) continue;
                count++;
                bool found = target[center];
                for (int yy = Math.Max(0, y - 2); !found && yy <= Math.Min(height - 1, y + 2); yy++)
                    for (int xx = Math.Max(0, x - 2); !found && xx <= Math.Min(width - 1, x + 2); xx++)
                        found = target[yy * width + xx];
                if (found) hit++;
            }
        return count == 0 ? 1.0 : (double)hit / count;
    }
}
'@

function Invoke-Motor([IO.FileInfo[]]$Documents, [string]$Worker, [bool]$Cache) {
    $local = Join-Path $Worker 'yerel'
    New-Item -ItemType Directory -Path $local -Force | Out-Null
    $list = Join-Path $Worker 'liste.json'
    $json = @{ documents = @($Documents | ForEach-Object FullName); font_cache = $Cache } | ConvertTo-Json
    [IO.File]::WriteAllText($list, $json, [Text.UTF8Encoding]::new($false))
    $start = [Diagnostics.ProcessStartInfo]::new($exePath, '--pdf "' + $list + '"')
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    foreach ($name in @('PATH', 'ProgramFiles', 'ProgramFiles(x86)', 'LOCALAPPDATA')) {
        $start.EnvironmentVariables[$name] = $local
    }
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $process = [Diagnostics.Process]::Start($start)
    try {
        if (-not $process.WaitForExit(20000)) {
            $process.Kill()
            $process.WaitForExit()
            throw 'PDF alt süreci zaman aşımına uğradı.'
        }
        if ($process.ExitCode -ne 0) { throw "PDF alt süreç çıkış kodu $($process.ExitCode)." }
        for ($i = 0; $i -lt $Documents.Count; $i++) {
            $result = Get-Content -Raw -LiteralPath (Join-Path $Worker "$i.json") | ConvertFrom-Json
            if ($null -eq $result.PSObject.Properties['Ok']) {
                throw "$($Documents[$i].Name) PDF üretemedi. $($result.Err)"
            }
            if ($result.Ok.fonts.Count -gt 0) { throw "Eksik yazı tipi: $($result.Ok.fonts -join ', ')." }
            if (-not (Test-Path -LiteralPath (Join-Path $Worker "$i.pdf") -PathType Leaf)) {
                throw "$($Documents[$i].Name) çıktısı eksik."
            }
        }
        if (-not $Cache -and (Test-Path -LiteralPath (Join-Path $local 'docxide-pdf'))) {
            throw 'Gömülü motor kapalı ayarda önbellek yazdı.'
        }
        $timer.ElapsedMilliseconds
    } finally { $process.Dispose() }
}

$env:CARGO_BUILD_JOBS = '6'
$env:CARGO_PROFILE_RELEASE_LTO = 'off'
$env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = '16'
& cargo run --release --manifest-path (Join-Path $root 'Cargo.toml') -p uzlastirma-documents --example qa_docs -- $docxDir --rapor-varyantlari
if ($LASTEXITCODE -ne 0) { throw "DOCX üretimi başarısız ($LASTEXITCODE)." }
$documents = @(Get-ChildItem -LiteralPath $docxDir -Filter '*.docx' | Sort-Object Name)
if ($documents.Count -ne 16) { throw "16 DOCX bekleniyordu, $($documents.Count) üretildi." }

$motorMs = Invoke-Motor $documents $workerDir $false
Write-Host "Gömülü alt süreç: 16/16 PDF, $motorMs ms, Office ve PowerShell yolları boş."
if ($Yenile) {
    $pwsh = Get-Command pwsh -ErrorAction SilentlyContinue
    if ($pwsh) {
        & $pwsh.Source -NoProfile -NonInteractive -File $PSCommandPath -WordInput $docxDir -WordOutput $wordDir
        if ($LASTEXITCODE -ne 0) { throw 'Word referansları üretilemedi.' }
    } else {
        Export-Word $documents $wordDir
    }
    New-Item -ItemType Directory -Path $reference -Force | Out-Null
}

$failed = 0
$pageCount = 0
for ($i = 0; $i -lt $documents.Count; $i++) {
    $stem = $documents[$i].BaseName
    $prefix = Join-Path $imageDir $stem
    & $pdftoppm -r 110 -png (Join-Path $workerDir "$i.pdf") $prefix
    if ($LASTEXITCODE -ne 0) { throw "Gömülü PDF sayfaları okunamadı. $stem" }
    if ($Yenile) {
        $wordPrefix = Join-Path $wordDir $stem
        & $pdftoppm -r 110 -png "$wordPrefix.pdf" $wordPrefix
        if ($LASTEXITCODE -ne 0) { throw "Word PDF sayfaları okunamadı. $stem" }
        $wordPages = @(Get-ChildItem -LiteralPath $wordDir -Filter "$stem-*.png" | Sort-Object Name)
        foreach ($page in $wordPages) {
            [PdfQa]::SaveMask($page.FullName, (Join-Path $reference $page.Name))
        }
        foreach ($old in Get-ChildItem -LiteralPath $reference -Filter "$stem-*.png") {
            if ($old.Name -notin $wordPages.Name) { Remove-Item -LiteralPath $old.FullName }
        }
    }
    $expected = @(Get-ChildItem -LiteralPath $reference -Filter "$stem-*.png" | Sort-Object Name)
    $pages = @(Get-ChildItem -LiteralPath $imageDir -Filter "$stem-*.png" | Sort-Object Name)
    if ($pages.Count -eq 0 -or $pages.Count -ne $expected.Count) {
        Write-Host "[HATA] $stem sayfa sayısı $($pages.Count), beklenen $($expected.Count)."
        $failed++
        continue
    }
    for ($page = 0; $page -lt $pages.Count; $page++) {
        $pageCount++
        try {
            $rates = [PdfQa]::Compare($expected[$page].FullName, $pages[$page].FullName)
            $ok = $rates[0] -ge 0.99 -and $rates[1] -ge 0.99
            if (-not $ok) { $failed++ }
            $tag = if ($ok) { 'tamam' } else { 'HATA' }
            Write-Host ('[{0}] {1}, Word {2:P2}, gömülü motor {3:P2}' -f $tag, $pages[$page].Name, $rates[0], $rates[1])
        } catch {
            $failed++
            Write-Host "[HATA] $($pages[$page].Name) $($_.Exception.Message)"
        }
    }
}

$offers = @($documents[0], $documents[1], $documents[0])
$cold = Invoke-Motor $offers (Join-Path $run 'teklif-onbelleksiz') $false
$cached = Invoke-Motor $offers (Join-Path $run 'teklif-onbellek-ilk') $true
$warmDirectory = Join-Path $run 'teklif-onbellek-ilk'
$warmOnly = Join-Path $run 'teklif-onbellek-hazir'
New-Item -ItemType Directory -Path $warmOnly -Force | Out-Null
if (Test-Path -LiteralPath (Join-Path $warmDirectory 'yerel/docxide-pdf')) {
    Copy-Item -LiteralPath (Join-Path $warmDirectory 'yerel') -Destination $warmOnly -Recurse
}
$warm = Invoke-Motor $offers $warmOnly $true
Write-Host "3 teklif PDF: önbelleksiz $cold ms, boş önbellekle $cached ms, hazır önbellekle $warm ms."
Write-Host "PDF denetimi: 16 belge, $pageCount sayfa, $failed hata."
Write-Host "Çıktılar: $run"
if ($failed) { exit 1 }
