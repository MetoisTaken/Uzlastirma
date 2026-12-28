#requires -Version 5.1
<#
  qa-windows-kosul.ps1 — Windows kosullari gercek pencere denemeleri (T-2):
    - salt-okunur : yazilamayan klasorde acilis ve mevcut veride kaydetme/belge denemesi
    - baglanti    : OneDrive benzeri baglantili klasor (NTFS junction) ile acilis
    - uzun-yol    : cok uzun klasor yolunda (>240 / >260 karakter) acilis, kayit, belge ve yedek
  NOT: Windows'un yuksek karsitlik temasi ve %150 metin boyutu ayarina DOKUNMAZ.

  Kullanim:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\qa-windows-kosul.ps1 [-Exe <exe>] [-Only salt-okunur,baglanti,uzun-yol]
#>
param(
    [string]$Exe = '',
    [string[]]$Only = @('salt-okunur', 'baglanti', 'uzun-yol')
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
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class QaDialog {
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr parent, EnumProc p, IntPtr l);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);

    public static string ReadMessageBoxText(IntPtr dlg) {
        var parts = new List<string>();
        EnumChildWindows(dlg, (c, l) => {
            var cls = new StringBuilder(64); GetClassName(c, cls, 64);
            if (cls.ToString() == "Static") {
                var sb = new StringBuilder(2048); GetWindowText(c, sb, 2048);
                if (sb.Length > 0) parts.Add(sb.ToString());
            }
            return true;
        }, IntPtr.Zero);
        return string.Join(" | ", parts);
    }
}
'@

$root = Split-Path -Parent $PSScriptRoot
if (-not $Exe) { $Exe = Join-Path $root 'target\release\Uzlastirma.exe' }
$Exe = (Resolve-Path -LiteralPath $Exe).Path

$work = Join-Path ([IO.Path]::GetTempPath()) ('uzl-winkosul-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force $work | Out-Null
$program = Join-Path $work 'UzlastirmaWin.exe'
Copy-Item -LiteralPath $Exe -Destination $program

$script:AclDirs = New-Object System.Collections.Generic.List[string]
$script:Junctions = New-Object System.Collections.Generic.List[string]
$script:Pass = 0
$script:Fail = 0
function Check([bool]$Ok, [string]$Label) {
    if ($Ok) { $script:Pass++; "  [tamam] $Label" }
    else { $script:Fail++; "  [HATA] $Label" }
}

function Launch-Raw([string]$DataDir) {
    $info = New-Object Diagnostics.ProcessStartInfo $program, ('--data-dir "' + $DataDir + '"')
    $info.UseShellExecute = $false; $info.CreateNoWindow = $true
    $info.EnvironmentVariables['UZ_REDUCED_MOTION'] = '1'
    $proc = [Diagnostics.Process]::Start($info)
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $mainWin = [IntPtr]::Zero
    $msgBox = [IntPtr]::Zero
    while ($sw.ElapsedMilliseconds -lt 6000) {
        if ($proc.HasExited) { break }
        foreach ($h in [QaWin]::Windows($proc.Id)) {
            $cls = [QaWin]::Class($h)
            if ($cls -eq '#32770') { $msgBox = $h; break }
            if ($cls -eq 'Window Class') { $mainWin = $h; break }
        }
        if ($msgBox -ne [IntPtr]::Zero -or $mainWin -ne [IntPtr]::Zero) { break }
        Start-Sleep -Milliseconds 50
    }
    $msgText = ''
    if ($msgBox -ne [IntPtr]::Zero) {
        $msgText = [QaDialog]::ReadMessageBoxText($msgBox)
        [QaWin]::Close($msgBox)
        Start-Sleep -Milliseconds 150
    }
    $app = $null
    if ($mainWin -ne [IntPtr]::Zero) {
        Start-Sleep -Milliseconds 350
        $app = [pscustomobject]@{ Process = $proc; Id = $proc.Id; Handle = $mainWin; Root = $UiaElement::FromHandle($mainWin) }
    }
    return [pscustomobject]@{
        Process = $proc
        MainWin = $mainWin
        MsgBox  = $msgBox
        MsgText = $msgText
        App     = $app
    }
}

function Cleanup-Launch($Res) {
    if ($Res -and $Res.Process -and -not $Res.Process.HasExited) {
        $Res.Process.Kill()
        $Res.Process.WaitForExit(3000) | Out-Null
    }
}

try {
    if (Want 'salt-okunur') {
        ''
        '=== 1. YAZILAMAYAN KLASOR (SALT OKUNUR ACL) ==='
        # A) Bos yazilamayan klasorde acilis
        $roEmpty = Join-Path $work 'salt-okunur-bos'
        New-Item -ItemType Directory -Force $roEmpty | Out-Null
        $script:AclDirs.Add($roEmpty)
        $null = & icacls $roEmpty /deny "${env:USERNAME}:(OI)(CI)(W,AD,WD,DC)" 2>&1
        $resA = Launch-Raw $roEmpty
        try {
            if ($resA.MsgBox -ne [IntPtr]::Zero) {
                "  [A-Bos] MessageBox acildi: $($resA.MsgText -replace '\r?\n', ' / ')"
            } elseif ($resA.App) {
                $isErr = Test-Name $resA.App 'Kayıtlar okunamadı'
                $isProf = Test-Name $resA.App 'Profili kaydet'
                $errDetail = (@($resA.App.Root.FindAll($Scope::Descendants, (New-Object System.Windows.Automation.PropertyCondition $UiaElement::ControlTypeProperty, $CT::Text)) | ForEach-Object { $_.Current.Name } | Where-Object { $_ -and $_ -notmatch '^(Anasayfa|Profil|Yedekleme|UYAP|Tema|Ayarlar ve hakkında|Sürüm|Yeni dosya|MENÜ)$' }) | Select-Object -Unique) -join ' || '
                "  [A-Bos] Ana pencere acildi (kurtarma=$isErr, profil=$isProf)"
                "  [A-Bos] Detay: $errDetail"
                Check ($isErr -and -not $isProf) 'Salt-okunur bos klasorde kurtarma ekrani acildi'
                Check ($errDetail -match 'yazma izni yok' -and $errDetail -notmatch 'os error 5|os error 183|Halen varolan') 'Salt-okunur bos klasorde anlasilir Turkce izin iletisi gosterildi'
            } else {
                "  [A-Bos] Pencere acilmadi, cikis kodu=$($resA.Process.ExitCode)"
            }
        } finally { Cleanup-Launch $resA }

        # B) Mevcut verisi olan klasoru salt okunur yapip acma ve kaydetme denemesi
        $roFull = Join-Path $work 'salt-okunur-dolu'
        $env:CARGO_BUILD_JOBS = '6'
        $env:CARGO_PROFILE_RELEASE_LTO = 'off'
        $env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = '16'
        $prev = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
        $null = & cargo run -q --release --manifest-path (Join-Path $root 'Cargo.toml') -p uzlastirma-app-core --example ornek_veri -- $roFull (Join-Path $root 'templates') dosya 2>&1
        $ErrorActionPreference = $prev
        New-Item -ItemType Directory -Force (Join-Path $roFull 'Veriler\backups') | Out-Null
        [IO.File]::WriteAllText((Join-Path $roFull 'Veriler\backups\last-auto-backup.txt'), [DateTimeOffset]::UtcNow.ToString('o'))
        [IO.File]::WriteAllText((Join-Path $roFull 'Veriler\.uzlastirma-theme'), 'light')
        [IO.File]::WriteAllText((Join-Path $roFull 'Veriler\.uzlastirma-window'), '1366,860')
        $script:AclDirs.Add($roFull)
        $null = & icacls $roFull /deny "${env:USERNAME}:(OI)(CI)(W,AD,WD,DC)" 2>&1
        $resB = Launch-Raw $roFull
        try {
            if ($resB.MsgBox -ne [IntPtr]::Zero) {
                "  [B-Dolu] MessageBox acildi: $($resB.MsgText -replace '\r?\n', ' / ')"
            } elseif ($resB.App) {
                $isErr = Test-Name $resB.App 'Kayıtlar okunamadı'
                $hasCase = Test-Name $resB.App '2026/105 — Basit yaralama'
                $errDetail = (@($resB.App.Root.FindAll($Scope::Descendants, (New-Object System.Windows.Automation.PropertyCondition $UiaElement::ControlTypeProperty, $CT::Text)) | ForEach-Object { $_.Current.Name } | Where-Object { $_ -and $_ -notmatch '^(Anasayfa|Profil|Yedekleme|UYAP|Tema|Ayarlar ve hakkında|Sürüm|Yeni dosya|MENÜ)$' }) | Select-Object -Unique) -join ' || '
                "  [B-Dolu] Ana pencere acildi (kurtarma=$isErr, dosya_listesi=$hasCase)"
                "  [B-Dolu] Detay: $errDetail"
                Check ($isErr -and -not $hasCase) 'Salt-okunur dolu klasorde kurtarma ekrani acildi'
                Check ($errDetail -match 'yazma izni yok' -and $errDetail -notmatch 'os error 183|Halen varolan') 'Salt-okunur dolu klasorde os error 183 yerine sade Turkce izin iletisi gosterildi'
                if ($hasCase) {
                    Click-Name $resB.App '2026/105 — Basit yaralama' $CT::Button 0 250
                    $offEdit = Find-One $resB.App 'Suç / suçlar' $CT::Edit
                    Set-Text $offEdit 'Salt okunur deneme'
                    Click-Name $resB.App 'Dosyayı kaydet' $CT::Button 0 350
                    $texts = @($resB.App.Root.FindAll($Scope::Descendants, (New-Object System.Windows.Automation.PropertyCondition $UiaElement::ControlTypeProperty, $CT::Text)) | ForEach-Object { $_.Current.Name } | Where-Object { $_ -match 'izin|yaz|hata|kaydedilemedi|okunamadı|erişilemiyor' })
                    "  [B-Dolu] Kaydetme sonrasi uyari/hata metinleri: $(($texts | Select-Object -Unique) -join ' || ')"
                }
            } else {
                "  [B-Dolu] Pencere acilmadi, cikis kodu=$($resB.Process.ExitCode)"
            }
        } finally { Cleanup-Launch $resB }
    }

    if (Want 'baglanti') {
        ''
        '=== 2. ONEDRIVE BENZERI BAGLANTILI KLASOR (NTFS JUNCTION) ==='
        $realDir = Join-Path $work 'gercek-hedef'
        $juncDir = Join-Path $work 'baglanti-klasor'
        $env:CARGO_BUILD_JOBS = '6'
        $env:CARGO_PROFILE_RELEASE_LTO = 'off'
        $env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = '16'
        $prev = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
        $null = & cargo run -q --release --manifest-path (Join-Path $root 'Cargo.toml') -p uzlastirma-app-core --example ornek_veri -- $realDir (Join-Path $root 'templates') dosya 2>&1
        $ErrorActionPreference = $prev
        New-Item -ItemType Directory -Force (Join-Path $realDir 'Veriler\backups') | Out-Null
        [IO.File]::WriteAllText((Join-Path $realDir 'Veriler\backups\last-auto-backup.txt'), [DateTimeOffset]::UtcNow.ToString('o'))
        [IO.File]::WriteAllText((Join-Path $realDir 'Veriler\.uzlastirma-theme'), 'light')
        [IO.File]::WriteAllText((Join-Path $realDir 'Veriler\.uzlastirma-window'), '1366,860')

        $null = & cmd /c mklink /J "`"$juncDir`"" "`"$realDir`"" 2>&1
        $script:Junctions.Add($juncDir)

        $resJ = Launch-Raw $juncDir
        try {
            if ($resJ.MsgBox -ne [IntPtr]::Zero) {
                "  [Junction] Acilista MessageBox: $($resJ.MsgText -replace '\r?\n', ' / ')"
                Check ($resJ.MsgText -match 'sembolik bağlantı') 'Junction klasoru guvenle reddedildi ve anlasilir ileti gosterildi'
            } elseif ($resJ.App) {
                $isErr = Test-Name $resJ.App 'Kayıtlar okunamadı'
                $hasCase = Test-Name $resJ.App '2026/105 — Basit yaralama'
                "  [Junction] Ana pencere acildi (kurtarma=$isErr, dosya_listesi=$hasCase)"
                # 7 sn bekle (depolama izleyicisi 5 sn gecikmeli uyari veriyor mu?)
                Start-Sleep -Seconds 7
                $warns = @($resJ.App.Root.FindAll($Scope::Descendants, (New-Object System.Windows.Automation.PropertyCondition $UiaElement::ControlTypeProperty, $CT::Text)) | ForEach-Object { $_.Current.Name } | Where-Object { $_ -match 'erişilemiyor|sembolik|doğrulanamadı|bağlantı|okunamadı' })
                "  [Junction] 7 sn sonra depolama uyarisi: $(($warns | Select-Object -Unique) -join ' || ')"
                if ($hasCase) {
                    Click-Name $resJ.App '2026/105 — Basit yaralama' $CT::Button 0 250
                    Click-Name $resJ.App 'Teklif formu' $CT::Button 0 200
                    Click-Name $resJ.App 'Teklifleri oluştur' $CT::Button 0 500
                    $msgs = @($resJ.App.Root.FindAll($Scope::Descendants, (New-Object System.Windows.Automation.PropertyCondition $UiaElement::ControlTypeProperty, $CT::Text)) | ForEach-Object { $_.Current.Name } | Where-Object { $_ -match 'sembolik|bağlantı|hata|oluşturuldu|durduruldu' })
                    "  [Junction] Teklif uretim denemesi: $(($msgs | Select-Object -Unique) -join ' || ')"
                }
            } else {
                "  [Junction] Pencere acilmadi, cikis kodu=$($resJ.Process.ExitCode)"
            }
        } finally { Cleanup-Launch $resJ }
    }

    if (Want 'uzun-yol') {
        ''
        '=== 3. COK UZUN KLASOR YOLU (>235 / >260 KARAKTER) ==='
        # A) DB yolu >260 karakter (onceden hazirlanmis bos DB ile gercek MAX_PATH siniri denenir)
        $seg = 'UzunKlasorAdiBolumu1234567890'
        $longDir = $work
        while ($longDir.Length -lt 235) {
            $longDir = Join-Path $longDir $seg
        }
        $dbExpectedA = Join-Path $longDir 'Veriler\data\uzlastirma.db'
        "  [UzunYol-A] Kok uzunlugu: $($longDir.Length) karakter, DB yolu: $($dbExpectedA.Length) karakter"
        New-Item -ItemType Directory -Force "\\?\$longDir" | Out-Null
        $env:CARGO_BUILD_JOBS = '6'; $env:CARGO_PROFILE_RELEASE_LTO = 'off'; $env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = '16'
        $prev = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
        $seedLongOut = & cargo run -q --release --manifest-path (Join-Path $root 'Cargo.toml') -p uzlastirma-app-core --example ornek_veri -- $longDir (Join-Path $root 'templates') bos 2>&1
        $seedLongExit = $LASTEXITCODE
        $ErrorActionPreference = $prev
        "  [UzunYol-A] Veritabani olusturma (260+ karakter): exit=$seedLongExit $(if ($seedLongExit -ne 0) { ($seedLongOut | Select-Object -First 3) -join ' | ' })"
        $resLA = Launch-Raw $longDir
        try {
            if ($resLA.MsgBox -ne [IntPtr]::Zero) {
                "  [UzunYol-A] Acilista MessageBox: $($resLA.MsgText -replace '\r?\n', ' / ')"
            } elseif ($resLA.App) {
                $isProf = Test-Name $resLA.App 'Profili kaydet'
                $isErr = Test-Name $resLA.App 'Kayıtlar okunamadı'
                $errDetail = (@($resLA.App.Root.FindAll($Scope::Descendants, (New-Object System.Windows.Automation.PropertyCondition $UiaElement::ControlTypeProperty, $CT::Text)) | ForEach-Object { $_.Current.Name } | Where-Object { $_ -and $_ -notmatch '^(Anasayfa|Profil|Yedekleme|UYAP|Tema|Ayarlar ve hakkında|Sürüm|Yeni dosya|MENÜ)$' }) | Select-Object -Unique) -join ' || '
                "  [UzunYol-A] Ana pencere acildi (profil=$isProf, kurtarma=$isErr)"
                if ($isErr) { "  [UzunYol-A] Detay: $errDetail" }
            }
        } finally { Cleanup-Launch $resLA }

        # B) Kok ~190 karakter (DB ~217 < 260, ama Dosyalar\Uzl.No...\Teklifler\Teklif-Formu-...docx > 260!)
        # Tamamen bos uzun klasorden dogrudan acilis denenir.
        $medDir = $work
        while ($medDir.Length -lt 185) {
            $medDir = Join-Path $medDir 'UzunAltKlasorBolumu12345'
        }
        "  [UzunYol-B] Kok uzunlugu: $($medDir.Length) karakter, DB yolu: $((Join-Path $medDir 'Veriler\data\uzlastirma.db').Length) karakter"
        New-Item -ItemType Directory -Force $medDir | Out-Null
        $longDir = $medDir
        # Uzun yolda acilis ve profil + dosya + teklif denemesi
        $produced = $false
        $resL = Launch-Raw $longDir
        try {
            if ($resL.MsgBox -ne [IntPtr]::Zero) {
                "  [UzunYol] Acilista MessageBox: $($resL.MsgText -replace '\r?\n', ' / ')"
            } elseif ($resL.App) {
                $isProf = Test-Name $resL.App 'Profili kaydet'
                $isErr = Test-Name $resL.App 'Kayıtlar okunamadı'
                "  [UzunYol] Ana pencere acildi (profil=$isProf, kurtarma=$isErr)"
                if ($isProf) {
                    Set-Text (Find-One $resL.App 'Ad ve soyad' $CT::Edit) 'Uzun Yol Deneme'
                    Set-Text (Find-One $resL.App 'T.C. kimlik numarası' $CT::Edit) '10000000146'
                    Set-Text (Find-One $resL.App 'Uzlaştırmacı sicil numarası' $CT::Edit) '12345'
                    Click-Name $resL.App 'Profili kaydet' $CT::Button 0 400
                    $onDash = Test-Name $resL.App 'Dosyalarda ara'
                    "  [UzunYol] Profil kaydetme: basarili=$onDash"
                    if ($onDash) {
                        Click-Name $resL.App 'Yeni dosya' $CT::Button 0 250
                        $agCombo = Find-One $resL.App 'Adli kurum' $CT::ComboBox
                        $agCombo.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Expand()
                        Start-Sleep -Milliseconds 100
                        [QaWin]::Key($resL.App.Handle, 0x28, 0x50); [QaWin]::Key($resL.App.Handle, 0x0D, 0x1C); Start-Sleep -Milliseconds 120
                        Set-Text (Find-One $resL.App 'Uzlaştırma numarası' $CT::Edit) '2026/901'
                        Set-Text (Find-One $resL.App 'C. Başsavcılığı Soruşturma No' $CT::Edit) '2026/9010'
                        Set-Text (Find-One $resL.App 'Suç / suçlar' $CT::Edit) 'Uzun yol sucu'
                        Set-Text (Find-One $resL.App 'Sürecin başlangıcı' $CT::Edit) '11.11.2026'
                        Click-Name $resL.App 'Dosyayı kaydet' $CT::Button 0 300
                        $savedCase = Test-Name $resL.App 'Açık'
                        "  [UzunYol] Dosya kaydetme: basarili=$savedCase"
                        if ($savedCase) {
                            Click-Name $resL.App 'Taraflar' $CT::Button 0 200
                            Set-Text (Find-One $resL.App 'Ad' $CT::Edit) 'UzunAd'
                            Set-Text (Find-One $resL.App 'Soyad' $CT::Edit) 'UzunSoyad'
                            Set-Text (Find-One $resL.App 'T.C. kimlik numarası' $CT::Edit) '10000000008'
                            Click-Name $resL.App 'Tarafı ekle' $CT::Button 0 300
                            Click-Name $resL.App 'Teklif formu' $CT::Button 0 200
                            Click-Name $resL.App 'Teklifleri oluştur' $CT::Button 0 1500
                            $hasClose = Test-Name $resL.App 'Kapat'
                            $msgs = @($resL.App.Root.FindAll($Scope::Descendants, (New-Object System.Windows.Automation.PropertyCondition $UiaElement::ControlTypeProperty, $CT::Text)) | ForEach-Object { $_.Current.Name } | Where-Object { $_ -match 'teklif|hata|yol|bulunamadı|oluşturuldu|os error' })
                            "  [UzunYol] Teklif uretimi (diyalog=$hasClose): $(($msgs | Select-Object -Unique) -join ' || ')"
                            $pdfCount = @(Get-ChildItem -Recurse -Path "\\?\$longDir\Dosyalar" -Filter '*.pdf' -ErrorAction SilentlyContinue).Count
                            $docxCount = @(Get-ChildItem -Recurse -Path "\\?\$longDir\Dosyalar" -Filter '*.docx' -ErrorAction SilentlyContinue).Count
                            "  [UzunYol] Dosyalar icinde olusan DOCX=$docxCount, PDF=$pdfCount"
                            $produced = $docxCount -ge 1 -and $pdfCount -ge 1
                        }
                    }
                }
            } else {
                "  [UzunYol] Pencere acilmadi, cikis kodu=$($resL.Process.ExitCode)"
            }
        } finally { Cleanup-Launch $resL }
        # Onceki adimlardan biri takilirsa da hata sayilsin
        Check $produced 'Uzun yol (kok 191 / DB 218 karakter): profil, dosya ve teklif DOCX+PDF uretildi'
    }
} finally {
    foreach ($j in $script:Junctions) {
        if (Test-Path -LiteralPath $j) { $null = & cmd /c rmdir "`"$j`"" 2>&1 }
    }
    foreach ($d in $script:AclDirs) {
        if (Test-Path -LiteralPath $d) { $null = & icacls $d /reset /T /C /Q 2>&1 }
    }
    # Uzun yol silme icin \\?\ on eki
    $null = & cmd /c rmdir /S /Q "\\?\$work" 2>&1
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}
"Windows kosul denetimi: $script:Pass gecti, $script:Fail kaldi."
exit ([int]($script:Fail -gt 0))
