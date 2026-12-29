#requires -Version 5.1
<#
  qa-guncelleme.ps1 — Otomatik güncellemeyi gerçek program penceresiyle uçtan uca dener.
  Ağ kullanmaz: geliştirme derlemesi, UZ_QA_UPDATE_DIR klasöründeki örnek yayını GitHub yerine okur.
  Önce: cargo build -p uzlastirma-ui
  Kullanım: powershell -ExecutionPolicy Bypass -File scripts\qa-guncelleme.ps1 [-Exe target\debug\Uzlastirma.exe]
#>
param([string]$Exe = '')
$root = Split-Path -Parent $PSScriptRoot
if (-not $Exe) { $Exe = Join-Path $root 'target\debug\Uzlastirma.exe' }
$Exe = (Resolve-Path $Exe).Path
. "$PSScriptRoot\qa-pencere-lib.ps1"
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$script:fail = 0
function Check([string]$Name, [bool]$Ok, [string]$Detail = '') {
    if ($Ok) { "  [tamam] $Name" } else { $script:fail++; "  [HATA]  $Name $Detail" }
}
function Wait-Until([scriptblock]$Test, [double]$Seconds) {
    $until = (Get-Date).AddSeconds($Seconds)
    do { if (& $Test) { return $true }; Start-Sleep -Milliseconds 50 } while ((Get-Date) -lt $until)
    return $false
}
# Dosya o anda değiştiriliyorsa boş değil "yok" döner; iki okunamayan dosya eşit sayılmaz.
function Hash([string]$Path) {
    try { $f = [IO.File]::Open($Path, 'Open', 'Read', 'ReadWrite, Delete') } catch { return "yok-$([guid]::NewGuid())" }
    try { [BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($f)) -replace '-' } finally { $f.Close() }
}
function Get-Running([string]$Path) { @(Get-Process Uzlastirma -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Path }) }
function Leftovers([string]$Dir) { @(Get-ChildItem -LiteralPath $Dir -Force | Where-Object { $_.Name -like '.uzl-update-*' -or $_.Name -like '*.onceki' -or $_.Name -like '*.yeni' }).Name }

$work = Join-Path ([IO.Path]::GetTempPath()) ('uzl-guncelleme-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
$feed = Join-Path $work 'yayin'; $badFeed = Join-Path $work 'bozuk-yayin'; $pack = Join-Path $work 'paket\Uzlastirma-Portable-win-x64'
New-Item -ItemType Directory -Force $feed, $badFeed, $pack | Out-Null
try {
    # "Yeni sürüm": aynı program, sonuna eklenen birkaç baytla özeti değişmiş hâli.
    $newExe = Join-Path $pack 'Uzlastirma.exe'
    Copy-Item $Exe $newExe
    $stream = [IO.File]::Open($newExe, 'Append'); $mark = [Text.Encoding]::ASCII.GetBytes('QA-YENI-SURUM'); $stream.Write($mark, 0, $mark.Length); $stream.Close()
    $name = 'Uzlastirma-Portable-win-x64.zip'
    [IO.Compression.ZipFile]::CreateFromDirectory((Split-Path $pack), (Join-Path $feed $name), 'Fastest', $false)
    $base = 'https://github.com/MetoisTaken/uzlastirma/releases/download/v99.0.0'
    $json = @{ tag_name = 'v99.0.0'; draft = $false; prerelease = $false; body = 'Deneme'; assets = @(
            @{ name = $name; browser_download_url = "$base/$name"; size = (Get-Item (Join-Path $feed $name)).Length },
            @{ name = 'SHA256SUMS.txt'; browser_download_url = "$base/SHA256SUMS.txt"; size = 100 }) } | ConvertTo-Json -Depth 4
    foreach ($f in $feed, $badFeed) { [IO.File]::WriteAllText((Join-Path $f 'latest'), $json) }
    [IO.File]::WriteAllText((Join-Path $feed 'SHA256SUMS.txt'), "$(Hash (Join-Path $feed $name))  $name`n")
    Copy-Item (Join-Path $feed $name) $badFeed
    [IO.File]::WriteAllText((Join-Path $badFeed 'SHA256SUMS.txt'), "$('0' * 64)  $name`n")
    $oldHash = Hash $Exe; $newHash = Hash $newExe

    # Kayıtlı bir profil; böylece program anasayfayla açılır.
    $sample = Join-Path $work 'ornek'
    & cargo run -q --locked --manifest-path (Join-Path $root 'Cargo.toml') -p uzlastirma-app-core --example ornek_veri -- $sample (Join-Path $root 'templates') profil
    if ($LASTEXITCODE -ne 0) { throw 'Örnek kayıt üretilemedi' }

    function New-Install([string]$Name) {
        $dir = Join-Path $work $Name
        Copy-Item -Recurse $sample $dir
        New-Item -ItemType Directory -Force (Join-Path $dir 'Dosyalar'), (Join-Path $dir 'Templates') | Out-Null
        'kullanici belgesi' | Set-Content (Join-Path $dir 'Dosyalar\not.txt')
        # 1.1.0 paketinden kalan metin ve kullanıcının aynı adlı kendi dosyası
        [IO.File]::WriteAllText((Join-Path $dir 'KULLANIM.txt'), 'UZLAŞTIRMA PROGRAMI — KULLANIM KILAVUZU')
        'kullanicinin notu' | Set-Content (Join-Path $dir 'LICENSE.TXT')
        Copy-Item $Exe (Join-Path $dir 'Uzlastirma.exe')
        $dir
    }
    function Open-Install([string]$Dir, [string]$Source, [hashtable]$More = @{}) {
        $e = @{ UZ_QA_UPDATE_DIR = $Source; UZ_DISABLE_UPDATE_CHECK = '0' }
        foreach ($k in $More.Keys) { $e[$k] = $More[$k] }
        Start-App (Join-Path $Dir 'Uzlastirma.exe') $Dir $e
    }

    'Açılışta otomatik güncelleme'
    $d = New-Install 'otomatik'; $p = Join-Path $d 'Uzlastirma.exe'; $clock = [Diagnostics.Stopwatch]::StartNew()
    $a = Open-Install $d $feed; $firstPid = $a.Id
    $restarted = Wait-Until { $r = Get-Running $p; $r.Count -eq 1 -and $r[0].Id -ne $firstPid -and [QaWin]::Windows($r[0].Id).Count -gt 0 } 20
    $seconds = [math]::Round($clock.Elapsed.TotalSeconds, 1)
    Check "Program kendiliğinden yeni sürümle açıldı ($seconds sn)" $restarted
    Check 'Program dosyası yenilendi' ((Hash $p) -eq $newHash)
    Check 'Eski paketin metni kaldırıldı' (Wait-Until { -not (Test-Path (Join-Path $d 'KULLANIM.txt')) } 3)
    Check 'Aynı adlı kullanıcı dosyası kaldı' (Test-Path (Join-Path $d 'LICENSE.TXT'))
    $hidden = { param($n) [bool]((Get-Item -Force (Join-Path $d $n)).Attributes -band [IO.FileAttributes]::Hidden) }
    Check 'Şablon klasörü ve iç dosyalar gizli' ((& $hidden 'Templates') -and (& $hidden '.uzlastirma-storage-id') -and (& $hidden 'Veriler\.uzlastirma-window'))
    Check 'Kayıt ve belge klasörleri görünür' (-not (& $hidden 'Veriler') -and -not (& $hidden 'Dosyalar'))
    Check 'Belgelere dokunulmadı' ((Get-Content (Join-Path $d 'Dosyalar\not.txt')) -eq 'kullanici belgesi')
    Check 'Geçici dosya kalmadı' (Wait-Until { (Leftovers $d).Count -eq 0 } 3) ((Leftovers $d) -join ', ')
    if ($restarted) {
        $second = (Get-Running $p)[0].Id; Start-Sleep -Seconds 4
        Check 'Yeniden başlatma döngüsü yok' (@(Get-Running $p | Where-Object { $_.Id -eq $second }).Count -eq 1)
        $handle = [QaWin]::Windows($second) | Where-Object { [QaWin]::Class($_) -eq 'Window Class' } | Select-Object -First 1
        $n = [pscustomobject]@{ Id = $second; Handle = $handle; Root = $UiaElement::FromHandle($handle) }
        $texts = @($n.Root.FindAll($Scope::Descendants, [System.Windows.Automation.Condition]::TrueCondition) | ForEach-Object { $_.Current.Name })
        Check 'Güncellendi bildirimi görünüyor' (@($texts | Where-Object { $_ -like 'Program * sürümüne güncellendi.' }).Count -gt 0)
    }
    Get-Running $p | Stop-Process -Force

    'Özeti tutmayan paket'
    $d = New-Install 'bozuk'; $p = Join-Path $d 'Uzlastirma.exe'
    $a = Open-Install $d $badFeed; Start-Sleep -Seconds 4
    Check 'Paket reddedildi, program açık kaldı' (-not $a.Process.HasExited -and (Hash $p) -eq $oldHash)
    Check 'Geçici dosya kalmadı' ((Leftovers $d).Count -eq 0) ((Leftovers $d) -join ', ')
    Stop-App $a

    'Ayarlardan kapatılmış denetim'
    $d = New-Install 'kapali'; $p = Join-Path $d 'Uzlastirma.exe'
    [IO.File]::WriteAllText((Join-Path $d 'Veriler\.uzlastirma-update'), '0')
    $a = Open-Install $d $feed; Start-Sleep -Seconds 4
    Check 'Güncelleme yapılmadı' (-not $a.Process.HasExited -and (Hash $p) -eq $oldHash)
    Stop-App $a

    'Kaydedilmemiş iş varken'
    $d = New-Install 'calisiyor'; $p = Join-Path $d 'Uzlastirma.exe'
    $a = Open-Install $d $feed @{ UZ_START_SCREEN = 'new' }
    Check 'Güncelleme hazır, program bekliyor' (Wait-Until { Test-Name $a 'Şimdi yeniden başlat' } 10)
    Check 'Program dosyasına henüz dokunulmadı' (-not $a.Process.HasExited -and (Hash $p) -eq $oldHash)
    Set-Text (Get-Edits $a)[0] '2026/999'
    Click-Name $a 'Şimdi yeniden başlat' $CT::Button
    Check 'Yeniden başlatmadan önce kaydetmek isteyip istemediği soruluyor' (Wait-Until { Test-Name $a 'Kaydetmeden çık' } 3)
    Click-Name $a 'Vazgeç' $CT::Button; Start-Sleep -Milliseconds 500
    Check 'Vazgeçince yazılanlar duruyor' (-not $a.Process.HasExited -and (Get-Text (Get-Edits $a)[0]) -eq '2026/999')
    Stop-App $a

    'Program kapanırken kurulum'
    $d = New-Install 'kapanis'; $p = Join-Path $d 'Uzlastirma.exe'
    $a = Open-Install $d $feed @{ UZ_START_SCREEN = 'new' }
    [void](Wait-Until { Test-Name $a 'Şimdi yeniden başlat' } 10)
    [QaWin]::Close($a.Handle)
    Check 'Program kapandı' ($a.Process.WaitForExit(5000))
    Check 'Yeni sürüm yerine kondu' ((Hash $p) -eq $newHash)
    Check 'Program kendiliğinden yeniden açılmadı' ((Get-Running $p).Count -eq 0)
}
finally {
    Get-Process Uzlastirma -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$work\*" } | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 300
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}
''
if ($script:fail) { "$script:fail denetim başarısız."; exit 1 }
'Bütün güncelleme denetimleri geçti.'
