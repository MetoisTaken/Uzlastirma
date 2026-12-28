#requires -Version 5.1
<#
  qa-olcumler.ps1 — T-1/T-2 kapsamli performans ve kaynak olcumleri.
  1, 200 ve 1000 dosyalik uydurma veriyle:
    - Exe boyutu
    - Acilis suresi (ms)
    - Listede kaydirma kare suresi (ortanca ve p95, hedef <= 16.7 ms)
    - Pencereyi 640 <-> 1900 px arasinda adim adim boyutlandirma kare suresi (ortanca ve p95)
    - Ozel bellek: anasayfa (1/200/1000), dolu dosya, belge uretiminden sonra (hedef <= 60 MB)
    - Bosta 30 saniyede harcanan islemci zamani (ms, hedef ~0)
    - Bir teklif + rapor uretim suresi (ms)

  Kullanim:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\qa-olcumler.ps1 [-Exe <exe>] [-Only liste,boyut,bellek,bosta,belge]
#>
param(
    [string]$Exe = '',
    [string[]]$Only = @('liste', 'boyut', 'bellek', 'bosta', 'belge')
)
. "$PSScriptRoot\qa-pencere-lib.ps1"

$selected = @{}
foreach ($item in $Only) {
    foreach ($part in ($item -split ',')) {
        $p = $part.Trim().ToLowerInvariant()
        if ($p) { $selected[$p] = $true }
    }
}
function Want([string]$Name) { $selected.ContainsKey($Name) }

Add-Type @'
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;

public static class QaPerf {
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int w, int t, uint f);
    [DllImport("user32.dll")] static extern bool UpdateWindow(IntPtr h);
    [DllImport("user32.dll")] static extern IntPtr SendMessageTimeout(IntPtr h, uint msg, IntPtr w, IntPtr l, uint flags, uint timeout, out IntPtr res);

    // Client boyutunu degistirir ve hedef pencerenin WM_SIZE + tek WM_PAINT cizimini bitirmesini bekler.
    // Not: RDW_INVALIDATE cift cizime yol acacagi icin yalniz UpdateWindow + WM_NULL kullanilir.
    public static double ResizeStepMs(IntPtr h, int clientW, int clientH) {
        RECT o, c;
        GetWindowRect(h, out o);
        GetClientRect(h, out c);
        int outerW = clientW + (o.R - o.L - c.R);
        int outerH = clientH + (o.B - o.T - c.B);
        var sw = Stopwatch.StartNew();
        SetWindowPos(h, IntPtr.Zero, 0, 0, outerW, outerH, 0x0016); // SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE
        UpdateWindow(h);
        IntPtr res;
        SendMessageTimeout(h, 0, IntPtr.Zero, IntPtr.Zero, 0x0002, 5000, out res); // WM_NULL, SMTO_ABORTIFHUNG
        sw.Stop();
        return sw.Elapsed.TotalMilliseconds;
    }
}
'@

$root = Split-Path -Parent $PSScriptRoot
if (-not $Exe) { $Exe = Join-Path $root 'target\release\Uzlastirma.exe' }
$Exe = (Resolve-Path -LiteralPath $Exe).Path
$exeInfo = Get-Item -LiteralPath $Exe
"EXE: $Exe"
("EXE_BOYUT: {0:N0} bayt ({1:F2} MB)" -f $exeInfo.Length, ($exeInfo.Length / 1MB))

$work = Join-Path ([IO.Path]::GetTempPath()) ('uzl-olcum-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force $work | Out-Null
$program = Join-Path $work 'UzlastirmaOlcum.exe'
Copy-Item -LiteralPath $Exe -Destination $program

$script:Misses = New-Object System.Collections.Generic.List[string]
$script:DataDirs = @{}

function Seed-Count([int]$Count) {
    if ($script:DataDirs.ContainsKey($Count)) { return $script:DataDirs[$Count] }
    $data = Join-Path $work "veri-$Count"
    $env:CARGO_BUILD_JOBS = '6'
    $env:CARGO_PROFILE_RELEASE_LTO = 'off'
    $env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = '16'
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    $out = & cargo run -q --release --manifest-path (Join-Path $root 'Cargo.toml') -p uzlastirma-app-core --example ornek_veri -- $data (Join-Path $root 'templates') cok $Count 2>&1
    $code = $LASTEXITCODE
    $ErrorActionPreference = $prev
    if ($code -ne 0) {
        $out | ForEach-Object { $_ }
        throw "Ornek veri uretilemedi ($Count)"
    }
    $backupDir = Join-Path $data 'Veriler\backups'
    New-Item -ItemType Directory -Force $backupDir | Out-Null
    [IO.File]::WriteAllText((Join-Path $backupDir 'last-auto-backup.txt'), [DateTimeOffset]::UtcNow.ToString('o'))
    [IO.File]::WriteAllText((Join-Path $data 'Veriler\.uzlastirma-theme'), 'light')
    [IO.File]::WriteAllText((Join-Path $data 'Veriler\.uzlastirma-window'), '1900,980')
    $script:DataDirs[$Count] = $data
    return $data
}

function Start-Timed([string]$Data, [string]$Size = '1900,980') {
    [IO.File]::WriteAllText((Join-Path $Data 'Veriler\.uzlastirma-theme'), 'light')
    [IO.File]::WriteAllText((Join-Path $Data 'Veriler\.uzlastirma-window'), $Size)
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $info = New-Object Diagnostics.ProcessStartInfo $program, ('--data-dir "' + $Data + '"')
    $info.UseShellExecute = $false; $info.CreateNoWindow = $true
    $info.EnvironmentVariables['UZ_REDUCED_MOTION'] = '1'
    $proc = [Diagnostics.Process]::Start($info)
    $handle = [IntPtr]::Zero
    while ($sw.ElapsedMilliseconds -lt 15000 -and $handle -eq [IntPtr]::Zero) {
        Start-Sleep -Milliseconds 10
        foreach ($h in [QaWin]::Windows($proc.Id)) {
            if ([QaWin]::Class($h) -eq 'Window Class') { $handle = $h; break }
        }
        if ($proc.HasExited) { throw "Program acilirken kapandi (kod $($proc.ExitCode))" }
    }
    if ($handle -eq [IntPtr]::Zero) { throw 'Pencere acilmadi' }
    $app = [pscustomobject]@{ Process = $proc; Id = $proc.Id; Handle = $handle; Root = $UiaElement::FromHandle($handle) }
    while ($sw.ElapsedMilliseconds -lt 15000 -and -not (Test-Name $app 'Dosyalarda ara')) {
        Start-Sleep -Milliseconds 10
    }
    $ms = [Math]::Round($sw.Elapsed.TotalMilliseconds, 1)
    return @($app, $ms)
}

function Select-All-Filter($App) {
    $combos = @($App.Root.FindAll($Scope::Descendants, (New-Object System.Windows.Automation.PropertyCondition $UiaElement::ControlTypeProperty, $CT::ComboBox)))
    if ($combos.Count -gt 0) {
        $cc = Center $App $combos[0]
        Click-At $App $cc[0] $cc[1] 160
        [QaWin]::Key($App.Handle, 0x28, 0x50); Start-Sleep -Milliseconds 30
        [QaWin]::Key($App.Handle, 0x28, 0x50); Start-Sleep -Milliseconds 30
        [QaWin]::Key($App.Handle, 0x0D, 0x1C); Start-Sleep -Milliseconds 220
    }
}

function Percentile([double[]]$Sorted, [double]$Pct) {
    if ($Sorted.Length -eq 0) { return 0.0 }
    $idx = [Math]::Min($Sorted.Length - 1, [int][Math]::Floor($Sorted.Length * $Pct))
    return [Math]::Round($Sorted[$idx], 2)
}

try {
    if (Want 'liste') {
        ''
        '=== 1. ACILIS, KAYDIRMA KARE SURESI VE ANASAYFA BELLEGI ==='
        $frameTimes = @{}
        $env:CARGO_BUILD_JOBS = '6'
        $env:CARGO_PROFILE_RELEASE_LTO = 'off'
        $env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = '16'
        $prev = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        $benchOut = & cargo test --release --manifest-path (Join-Path $root 'Cargo.toml') -p uzlastirma-ui bench_liste_kare_suresi -- --ignored --nocapture 2>&1
        $benchExit = $LASTEXITCODE
        $ErrorActionPreference = $prev
        if ($benchExit -ne 0) {
            $benchOut | ForEach-Object { $_ }
            $script:Misses.Add("Kaydirma kare suresi testi basarisiz (kod $benchExit)")
        }
        foreach ($line in $benchOut) {
            if ($line -match 'BENCH_FRAME count=(\d+) median_ms=([\d\.]+) p95_ms=([\d\.]+)') {
                $frameTimes[[int]$Matches[1]] = @{
                    Median = [double]::Parse($Matches[2], [Globalization.CultureInfo]::InvariantCulture)
                    P95    = [double]::Parse($Matches[3], [Globalization.CultureInfo]::InvariantCulture)
                }
            }
        }

        'Dosya | Acilis (ms) | Kaydirma ort/p95 (ms) | Ozel bellek (MB) | Calisma kumesi (MB)'
        '------|-------------|-----------------------|------------------|--------------------'
        foreach ($count in 1, 200, 1000) {
            $data = Seed-Count $count
            $r = Start-Timed $data '1900,980'
            $app = $r[0]; $startMs = $r[1]
            try {
                Select-All-Filter $app
                Start-Sleep -Milliseconds 250
                $app.Process.Refresh()
                $privMb = [Math]::Round($app.Process.PrivateMemorySize64 / 1MB, 1)
                $wsMb = [Math]::Round($app.Process.WorkingSet64 / 1MB, 1)
            } finally {
                Stop-App $app
            }
            $f = $frameTimes[$count]
            $med = if ($f) { $f.Median } else { -1 }
            $p95 = if ($f) { $f.P95 } else { -1 }
            if ($med -gt 16.7 -or $med -lt 0) { $script:Misses.Add("Kaydirma ortanca ($count dosya): $med ms > 16.7 ms") }
            if ($privMb -gt 60.0) { $script:Misses.Add("Anasayfa ozel bellek ($count dosya): $privMb MB > 60 MB") }
            '{0,5} | {1,11} | {2,9} / {3,-9} | {4,16} | {5,18}' -f $count, $startMs, $med, $p95, $privMb, $wsMb
        }
    }

    if (Want 'boyut') {
        ''
        '=== 2. PENCERE BOYUTLANDIRMA (640 <-> 1900 px ADIM ADIM, UIA BAGLI OLMADAN) ==='
        $widths = @()
        for ($w = 640; $w -le 1900; $w += 60) { $widths += $w }
        for ($w = 1840; $w -ge 640; $w -= 60) { $widths += $w }
        'Dosya | Adim | Ortanca (ms) | p95 (ms) | En yuksek (ms)'
        '------|------|--------------|----------|---------------'
        foreach ($count in 1, 200, 1000) {
            $data = Seed-Count $count
            [IO.File]::WriteAllText((Join-Path $data 'Veriler\.uzlastirma-theme'), 'light')
            [IO.File]::WriteAllText((Join-Path $data 'Veriler\.uzlastirma-window'), '1024,760')
            $info = New-Object Diagnostics.ProcessStartInfo $program, ('--data-dir "' + $data + '"')
            $info.UseShellExecute = $false; $info.CreateNoWindow = $true
            $info.EnvironmentVariables['UZ_REDUCED_MOTION'] = '1'
            $proc = [Diagnostics.Process]::Start($info)
            $handle = [IntPtr]::Zero
            $swWait = [Diagnostics.Stopwatch]::StartNew()
            while ($swWait.ElapsedMilliseconds -lt 15000 -and $handle -eq [IntPtr]::Zero) {
                Start-Sleep -Milliseconds 20
                foreach ($h in [QaWin]::Windows($proc.Id)) {
                    if ([QaWin]::Class($h) -eq 'Window Class') { $handle = $h; break }
                }
                if ($proc.HasExited) { throw "Program acilirken kapandi (boyut/$count)" }
            }
            if ($handle -eq [IntPtr]::Zero) { throw "Pencere acilmadi (boyut/$count)" }
            try {
                Start-Sleep -Milliseconds 400
                # Isinma
                [void][QaPerf]::ResizeStepMs($handle, 640, 760)
                Start-Sleep -Milliseconds 100
                $samples = New-Object System.Collections.Generic.List[double]
                $stepDetails = New-Object System.Collections.Generic.List[object]
                foreach ($w in $widths) {
                    $h = if ($w -lt 900) { 620 } elseif ($w -lt 1400) { 800 } else { 960 }
                    $ms = [QaPerf]::ResizeStepMs($handle, $w, $h)
                    $samples.Add($ms)
                    $stepDetails.Add([pscustomobject]@{ W = $w; H = $h; Ms = [Math]::Round($ms, 2) })
                }
            } finally {
                if (-not $proc.HasExited) { $proc.Kill(); $proc.WaitForExit(3000) | Out-Null }
            }
            $sorted = @($samples | Sort-Object)
            $med = Percentile $sorted 0.50
            $p95 = Percentile $sorted 0.95
            $max = [Math]::Round($sorted[$sorted.Length - 1], 2)
            $top3 = ($stepDetails | Sort-Object Ms -Descending | Select-Object -First 3 | ForEach-Object { "$($_.W)x$($_.H)=$($_.Ms)ms" }) -join ', '
            if ($med -gt 16.7) { $script:Misses.Add("Boyutlandirma ortanca ($count dosya): $med ms > 16.7 ms") }
            if ($p95 -gt 16.7) { $script:Misses.Add("Boyutlandirma p95 ($count dosya): $p95 ms > 16.7 ms (en yavas: $top3)") }
            '{0,5} | {1,4} | {2,12} | {3,8} | {4,14}  [{5}]' -f $count, $sorted.Length, $med, $p95, $max, $top3
        }
    }

    if (Want 'bellek' -or Want 'belge') {
        ''
        '=== 3. DOLU DOSYA BELLEGI VE BIR TEKLIF + RAPOR URETIM SURESI ==='
        $rich = Join-Path $work 'veri-tek-teklif'
        $env:CARGO_BUILD_JOBS = '6'
        $env:CARGO_PROFILE_RELEASE_LTO = 'off'
        $env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = '16'
        $prev = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        $null = & cargo run -q --release --manifest-path (Join-Path $root 'Cargo.toml') -p uzlastirma-app-core --example ornek_veri -- $rich (Join-Path $root 'templates') dosya 2>&1
        $code = $LASTEXITCODE
        $ErrorActionPreference = $prev
        if ($code -ne 0) { throw "Ornek veri (dosya) uretilemedi" }
        $backupDir = Join-Path $rich 'Veriler\backups'
        New-Item -ItemType Directory -Force $backupDir | Out-Null
        [IO.File]::WriteAllText((Join-Path $backupDir 'last-auto-backup.txt'), [DateTimeOffset]::UtcNow.ToString('o'))

        $r = Start-Timed $rich '1366,860'
        $app = $r[0]
        try {
            Start-Sleep -Milliseconds 300
            $app.Process.Refresh()
            $memHomePriv = [Math]::Round($app.Process.PrivateMemorySize64 / 1MB, 1)
            $memHomeWs = [Math]::Round($app.Process.WorkingSet64 / 1MB, 1)

            # 1 tarafli dosya: 2026/103 — Taksirle yaralama (1 Supheli = 1 teklif alicisi)
            Click-Name $app '2026/103 — Taksirle yaralama' $CT::Button 0 250
            $null = Find-One $app 'Dosyayı kaydet'
            Start-Sleep -Milliseconds 250
            $app.Process.Refresh()
            $memCasePriv = [Math]::Round($app.Process.PrivateMemorySize64 / 1MB, 1)
            $memCaseWs = [Math]::Round($app.Process.WorkingSet64 / 1MB, 1)

            # Rapor sonucu ve yeri bos olabilir; doldur ve kaydet
            Click-Name $app 'Uzlaştırma Raporu' $CT::Button 0 250
            $resCombo = Find-One $app 'Uzlaştırma sonucu' $CT::ComboBox
            $rc = Center $app $resCombo
            Click-At $app $rc[0] $rc[1] 150
            [QaWin]::Key($app.Handle, 0x28, 0x50); Start-Sleep -Milliseconds 40
            [QaWin]::Key($app.Handle, 0x0D, 0x1C); Start-Sleep -Milliseconds 120
            Set-Text (Find-One $app 'Rapor tarihi' $CT::Edit) '24.12.2026'
            Set-Text (Find-One $app 'Rapor yeri' $CT::Edit) 'Silivri'
            Click-Name $app 'Dosyayı kaydet' $CT::Button 0 250

            # 1 teklif uretimi
            Click-Name $app 'Teklif formu' $CT::Button 0 200
            $swOffer = [Diagnostics.Stopwatch]::StartNew()
            Click-Name $app 'Teklifleri oluştur' $CT::Button 0 50
            $null = Find-One $app 'Kapat' $CT::Button 0 20000
            $offerMs = [Math]::Round($swOffer.Elapsed.TotalMilliseconds, 1)
            Click-Name $app 'Kapat' $CT::Button 0 200

            # 1 rapor uretimi
            Click-Name $app 'Uzlaştırma Raporu' $CT::Button 0 200
            Set-Text (Find-One $app 'Sürecin anlatımı' $CT::Edit) 'Taraflarla görüşüldü ve uzlaşma sağlandı.'
            $swReport = [Diagnostics.Stopwatch]::StartNew()
            Click-Name $app 'Raporu oluştur' $CT::Button 0 50
            $null = Find-One $app 'Kapat' $CT::Button 0 20000
            $reportMs = [Math]::Round($swReport.Elapsed.TotalMilliseconds, 1)
            Click-Name $app 'Kapat' $CT::Button 0 200

            Start-Sleep -Milliseconds 1000
            $app.Process.Refresh()
            $memAfterPriv = [Math]::Round($app.Process.PrivateMemorySize64 / 1MB, 1)
            $memAfterWs = [Math]::Round($app.Process.WorkingSet64 / 1MB, 1)

            "Anasayfa ozel bellek        : $memHomePriv MB (WS $memHomeWs MB)"
            "Dolu dosya ozel bellek      : $memCasePriv MB (WS $memCaseWs MB)"
            "Belge sonrasi ozel bellek   : $memAfterPriv MB (WS $memAfterWs MB)"
            "1 teklif uretim suresi      : $offerMs ms"
            "1 rapor uretim suresi       : $reportMs ms"
            ("Teklif + rapor toplam       : {0:F1} ms" -f ($offerMs + $reportMs))

            if ($memCasePriv -gt 60.0) { $script:Misses.Add("Dolu dosya ozel bellek: $memCasePriv MB > 60 MB") }
            if ($memAfterPriv -gt 60.0) { $script:Misses.Add("Belge sonrasi ozel bellek: $memAfterPriv MB > 60 MB") }
        } finally {
            Stop-App $app
        }
    }

    if (Want 'bosta') {
        ''
        '=== 4. BOSTA 30 SANIYE ISLEMCI ZAMANI ==='
        $data200 = Seed-Count 200
        $r = Start-Timed $data200 '1366,860'
        $app = $r[0]
        try {
            Start-Sleep -Seconds 2
            $app.Process.Refresh()
            $cpu0 = $app.Process.TotalProcessorTime.TotalMilliseconds
            $priv0 = [Math]::Round($app.Process.PrivateMemorySize64 / 1MB, 1)
            $swIdle = [Diagnostics.Stopwatch]::StartNew()
            Start-Sleep -Seconds 30
            $elapsedSec = $swIdle.Elapsed.TotalSeconds
            $app.Process.Refresh()
            $cpu1 = $app.Process.TotalProcessorTime.TotalMilliseconds
            $priv1 = [Math]::Round($app.Process.PrivateMemorySize64 / 1MB, 1)
            $cpuDeltaMs = [Math]::Round($cpu1 - $cpu0, 1)
            $cpuPct = [Math]::Round(($cpuDeltaMs / ($elapsedSec * 1000.0)) * 100.0, 3)
            "Bosta sure                  : $([Math]::Round($elapsedSec, 2)) sn"
            "Harcanan islemci zamani     : $cpuDeltaMs ms (%$cpuPct tek cekirdek)"
            "Ozel bellek (basi -> sonu)  : $priv0 MB -> $priv1 MB"
            if ($cpuDeltaMs -gt 300.0) { $script:Misses.Add("Bosta 30 sn islemci: $cpuDeltaMs ms (hedef ~0)") }
        } finally {
            Stop-App $app
        }
    }
} finally {
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}

''
if ($script:Misses.Count -gt 0) {
    "HEDEF ASIMI / BULGU ($($script:Misses.Count)):"
    foreach ($m in $script:Misses) { "  - $m" }
    exit 1
}
'Tum olcum hedefleri saglandi.'
exit 0
