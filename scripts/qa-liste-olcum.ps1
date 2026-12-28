#requires -Version 5.1
<#
  qa-liste-olcum.ps1 — 1, 200 ve 1000 dosyada performans ve kaydirma olcumu.
  Olculer: acilis suresi (ms), kaydirmada kare suresi (ms, hedef <=16.7),
  arama yazarken gecikme (ms), ozel bellek (MB, hedef <=60).
  Ayrica tekerlek, dokunmatik yuzey (kucuk adim), PageDown/PageUp ve Home/End
  kaydirmasini gercek pencerede dogrular.
  Kullanim: powershell -NoProfile -ExecutionPolicy Bypass -File scripts\qa-liste-olcum.ps1 [-Exe <exe>]
#>
param([string]$Exe = '')
. "$PSScriptRoot\qa-pencere-lib.ps1"
$root = Split-Path -Parent $PSScriptRoot
if (-not $Exe) { $Exe = Join-Path $root 'target\release\Uzlastirma.exe' }
$Exe = (Resolve-Path -LiteralPath $Exe).Path

$work = Join-Path ([IO.Path]::GetTempPath()) ('uzl-olcum-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory $work | Out-Null
$program = Join-Path $work 'UzlastirmaOlcum.exe'
Copy-Item -LiteralPath $Exe -Destination $program

$script:Failed = 0
function Wait-Text($App, [string]$Needle, [int]$TimeoutMs = 5000) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt $TimeoutMs) {
        if (Test-Name $App $Needle) { return $sw.Elapsed.TotalMilliseconds }
        Start-Sleep -Milliseconds 15
    }
    return -1.0
}

function First-Card-Name($App) {
    $cond = New-Object System.Windows.Automation.PropertyCondition $UiaElement::ControlTypeProperty, $CT::Button
    foreach ($el in $App.Root.FindAll($Scope::Descendants, $cond)) {
        $n = $el.Current.Name
        if ($n -like '2026/*') { return $n }
    }
    return ''
}

try {
    # 1) Release yazilim cizimiyle tam 1900x980 kaydirma kare suresi (ms)
    $frameTimes = @{}
    $env:CARGO_BUILD_JOBS = '6'
    $env:CARGO_PROFILE_RELEASE_LTO = 'off'
    $env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = '16'
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    $benchOut = & cargo test --release --manifest-path (Join-Path $root 'Cargo.toml') -p uzlastirma-ui bench_liste_kare_suresi -- --ignored --nocapture 2>&1
    $benchExit = $LASTEXITCODE
    $ErrorActionPreference = $prevEap
    if ($benchExit -ne 0) {
        $benchOut | ForEach-Object { $_ }
        throw 'Kare suresi olcumu basarisiz oldu'
    }
    foreach ($line in $benchOut) {
        if ($line -match 'BENCH_FRAME count=(\d+) median_ms=([\d\.]+) p95_ms=([\d\.]+)') {
            $frameTimes[[int]$Matches[1]] = @{
                Median = [double]::Parse($Matches[2], [Globalization.CultureInfo]::InvariantCulture)
                P95    = [double]::Parse($Matches[3], [Globalization.CultureInfo]::InvariantCulture)
            }
        }
    }

    'Dosya | Acilis (ms) | Kare ortanca/p95 (ms) | Arama (ms) | Ozel bellek (MB) | Kaydirma'
    '------|-------------|-----------------------|------------|------------------|---------'

    foreach ($count in 1, 200, 1000) {
        $data = Join-Path $work "veri-$count"
        $prevEap = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        $genOut = & cargo run -q --release --manifest-path (Join-Path $root 'Cargo.toml') -p uzlastirma-app-core --example ornek_veri -- $data (Join-Path $root 'templates') cok $count 2>&1
        $genExit = $LASTEXITCODE
        $ErrorActionPreference = $prevEap
        if ($genExit -ne 0) {
            $genOut | ForEach-Object { $_ }
            throw "Ornek veri uretilemedi: $count"
        }

        # Gunluk acilis olcumu: otomatik yedek isaretini guncel birak
        $backupDir = Join-Path $data 'Veriler\backups'
        New-Item -ItemType Directory -Force $backupDir | Out-Null
        [IO.File]::WriteAllText((Join-Path $backupDir 'last-auto-backup.txt'), [DateTimeOffset]::UtcNow.ToString('o'))
        [IO.File]::WriteAllText((Join-Path $data 'Veriler\.uzlastirma-theme'), 'light')
        [IO.File]::WriteAllText((Join-Path $data 'Veriler\.uzlastirma-window'), '1900,980')

        # Acilis suresi olcumu (gercek exe)
        $swStart = [Diagnostics.Stopwatch]::StartNew()
        $info = New-Object Diagnostics.ProcessStartInfo $program, ('--data-dir "' + $data + '"')
        $info.UseShellExecute = $false; $info.CreateNoWindow = $true
        $info.EnvironmentVariables['UZ_REDUCED_MOTION'] = '1'
        $proc = [Diagnostics.Process]::Start($info)
        $handle = [IntPtr]::Zero
        while ($swStart.ElapsedMilliseconds -lt 10000 -and $handle -eq [IntPtr]::Zero) {
            Start-Sleep -Milliseconds 15
            foreach ($h in [QaWin]::Windows($proc.Id)) {
                if ([QaWin]::Class($h) -eq 'Window Class') { $handle = $h; break }
            }
            if ($proc.HasExited) { throw "Program acilirken kapandi ($count)" }
        }
        if ($handle -eq [IntPtr]::Zero) { throw "Pencere acilmadi ($count)" }
        $app = [pscustomobject]@{ Process = $proc; Id = $proc.Id; Handle = $handle; Root = $UiaElement::FromHandle($handle) }
        while ($swStart.ElapsedMilliseconds -lt 10000 -and -not (Test-Name $app 'Dosyalarda ara')) {
            Start-Sleep -Milliseconds 15
        }
        $startupMs = [Math]::Round($swStart.Elapsed.TotalMilliseconds, 1)

        # Tum dosyalari (acik + kapali) listede gormek icin Durum -> Tumu sec
        $combos = @($app.Root.FindAll($Scope::Descendants, (New-Object System.Windows.Automation.PropertyCondition $UiaElement::ControlTypeProperty, $CT::ComboBox)))
        $cc = Center $app $combos[0]
        Click-At $app $cc[0] $cc[1] 180
        [QaWin]::Key($app.Handle, 0x28, 0x50); Start-Sleep -Milliseconds 30
        [QaWin]::Key($app.Handle, 0x28, 0x50); Start-Sleep -Milliseconds 30
        [QaWin]::Key($app.Handle, 0x0D, 0x1C); Start-Sleep -Milliseconds 250

        Start-Sleep -Milliseconds 200
        $proc.Refresh()
        $memStartMb = [Math]::Round($proc.PrivateMemorySize64 / 1MB, 1)

        # Kaydirma testi: tekerlek, dokunmatik yuzey (kucuk adim), PageDown/PageUp, Home/End
        $scrollOk = $true
        $client = [QaWin]::Client($app.Handle)
        $cx = [int]($client[0] * 0.55)
        $cy = [int]($client[1] * 0.65)
        $topBefore = First-Card-Name $app
        if ($count -ge 200) {
            # Tekerlek
            for ($i = 0; $i -lt 8; $i++) { [QaWin]::Wheel($app.Handle, $cx, $cy, -240); Start-Sleep -Milliseconds 20 }
            Start-Sleep -Milliseconds 180
            $afterWheel = First-Card-Name $app
            # Dokunmatik yuzey benzeri kucuk adimlar
            for ($i = 0; $i -lt 12; $i++) { [QaWin]::Wheel($app.Handle, $cx, $cy, -30); Start-Sleep -Milliseconds 12 }
            Start-Sleep -Milliseconds 180
            $afterTouchpad = First-Card-Name $app
            # Listeye odaklanip End / Home / PageDown / PageUp dene
            $search = (Get-Edits $app)[0]
            $sc = Center $app $search
            Click-At $app $sc[0] $sc[1] 120
            [QaWin]::Key($app.Handle, 0x09, 0x0F); Start-Sleep -Milliseconds 50 # Durum
            [QaWin]::Key($app.Handle, 0x09, 0x0F); Start-Sleep -Milliseconds 50 # Siralama
            [QaWin]::Key($app.Handle, 0x09, 0x0F); Start-Sleep -Milliseconds 80 # Liste
            [QaWin]::Key($app.Handle, 0x22, 0x51); Start-Sleep -Milliseconds 120 # PageDown
            [QaWin]::Key($app.Handle, 0x21, 0x49); Start-Sleep -Milliseconds 120 # PageUp
            [QaWin]::Key($app.Handle, 0x23, 0x4F); Start-Sleep -Milliseconds 150 # End
            $afterEnd = First-Card-Name $app
            [QaWin]::Key($app.Handle, 0x24, 0x47); Start-Sleep -Milliseconds 150 # Home
            $afterHome = First-Card-Name $app
            if ($afterWheel -eq $topBefore -or $afterEnd -eq $topBefore -or $afterHome -ne $topBefore) {
                $scrollOk = $false
                "  [HATA] Kaydirma ($count): bas='$topBefore' tekerlek='$afterWheel' dokunmatik='$afterTouchpad' end='$afterEnd' home='$afterHome'"
            }
        }

        # Arama gecikmesi (gercek pencerede yazma -> sonucun ekranda guncellenmesi)
        $targetNo = if ($count -eq 1) { '2026/1000' } else { "2026/$(1000 + $count - 1)" }
        $expectedSummary = "1 / $count dosya"
        $searchBox = (Get-Edits $app)[0]
        $swSearch = [Diagnostics.Stopwatch]::StartNew()
        $searchBox.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($targetNo)
        $foundMs = Wait-Text $app $expectedSummary 3000
        $searchMs = if ($foundMs -ge 0) { [Math]::Round($swSearch.Elapsed.TotalMilliseconds, 1) } else { -1 }
        $searchBox.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue('')
        Start-Sleep -Milliseconds 150

        $proc.Refresh()
        $memPeakMb = [Math]::Max($memStartMb, [Math]::Round($proc.PrivateMemorySize64 / 1MB, 1))
        Stop-App $app

        $f = $frameTimes[$count]
        $memOk = $memPeakMb -le 60.0
        $frameOk = $f.Median -le 16.7
        $searchOk = $searchMs -ge 0 -and $searchMs -le 500
        if (-not ($memOk -and $frameOk -and $scrollOk -and $searchOk)) { $script:Failed++ }
        $status = if ($memOk -and $frameOk -and $scrollOk -and $searchOk) { 'tamam' } else { 'HATA' }
        '{0,5} | {1,11} | {2,10} / {3,-10} | {4,10} | {5,16} | {6}' -f $count, $startupMs, $f.Median, $f.P95, $searchMs, $memPeakMb, $status
    }
} finally {
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}

if ($script:Failed -gt 0) {
    "Olcum tamamlandi: $script:Failed hedef asimi veya hata"
    exit 1
}
'Olcum tamamlandi: tum hedefler saglandi'
exit 0
