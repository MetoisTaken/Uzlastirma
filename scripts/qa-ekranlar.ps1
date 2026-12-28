#requires -Version 5.1
<#
  qa-ekranlar.ps1 — Programın bütün ekranlarını, durumlarını ve pencerelerini PNG olarak alır.
  Fareyi ve klavyeyi ele geçirmez; yalnız uydurma kayıtların kopyasıyla çalışır.
  Kullanım: powershell -ExecutionPolicy Bypass -File scripts\qa-ekranlar.ps1 -Exe <exe> -Out <klasör> [-Data <hazır örnek kök>] [-Only ekran,taraf]
  -Data içinde bos, profil ve belge alt klasörleri bulunur; verilmezse üretilir.
  Çıktı adı: <tema>-<ekran>.png veya <boyut>-<ekran>.png. İki sürümün klasörleri aynı adlarla karşılaştırılır.
#>
param([Parameter(Mandatory = $true)][string]$Exe, [Parameter(Mandatory = $true)][string]$Out, [string]$Data = '', [string[]]$Only = @(), [string]$Job = '')
$root = Split-Path -Parent $PSScriptRoot
$jobs = @('ekran', 'sekme', 'taraf', 'pencere', 'belge', 'liste', 'durum' | ForEach-Object { "$_-light"; "$_-dark" }) + @('dar', 'orta', 'genis', 'o125', 'o150', 'o200')
if (-not $Job) {
    . "$PSScriptRoot\qa-pencere-lib.ps1"
    New-Item -ItemType Directory -Force $Out | Out-Null
    $Out = (Resolve-Path $Out).Path; $Exe = (Resolve-Path $Exe).Path
    $work = Join-Path ([IO.Path]::GetTempPath()) ('uzl-ekran-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
    New-Item -ItemType Directory $work | Out-Null
    if (-not $Data) {
        $Data = Join-Path $work 'ornek'
        foreach ($k in 'bos', 'profil', 'belge') {
            & cargo run -q --manifest-path (Join-Path $root 'Cargo.toml') -p uzlastirma-app-core --example ornek_veri -- (Join-Path $Data $k) (Join-Path $root 'templates') $k
            if ($LASTEXITCODE -ne 0) { throw "Örnek kayıtlar üretilemedi: $k" }
        }
    }
    $Data = (Resolve-Path $Data).Path
    # -File ile çağrıldığında "a,b" tek metin gelir.
    $Only = @($Only | ForEach-Object { $_ -split ',' } | Where-Object { $_ })
    $list = @($jobs | Where-Object { $j = $_; -not $Only -or ($Only | Where-Object { $j -eq $_ -or $j -like "$_-*" }) })
    $env:UZ_QA_KILIT = '1'; $env:UZ_QA_IS = $work
    $run = @()
    foreach ($j in $list) {
        while (@($run | Where-Object { -not $_.HasExited }).Count -ge 4) { Start-Sleep -Milliseconds 100 }
        $run += Start-Process powershell -NoNewWindow -PassThru -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"", '-Exe', "`"$Exe`"", '-Out', "`"$Out`"", '-Data', "`"$Data`"", '-Job', $j
    }
    foreach ($r in $run) { $r.WaitForExit() }
    Remove-Item -Recurse -Force $work
    "Ekran görüntüsü: $(@(Get-ChildItem $Out -Filter *.png).Count) dosya, $Out"
    return
}
. "$PSScriptRoot\qa-pencere-lib.ps1"
$group, $theme = $Job -split '-'; if (-not $theme) { $theme = 'light' }
$dir = Join-Path $env:UZ_QA_IS $Job; New-Item -ItemType Directory -Force $dir | Out-Null
$program = Join-Path $dir 'UzlastirmaSinama.exe'; Copy-Item $Exe $program -Force
$slot = 60 * ([array]::IndexOf($jobs, $Job) % 4)
$big = '1366,980'
function Use-Data([string]$Name) { $t = Join-Path $dir "veri-$Name"; if (Test-Path $t) { Remove-Item -Recurse -Force $t }; Copy-Item -Recurse (Join-Path $Data $Name) $t; $t }
function Open([string]$Folder, [hashtable]$Env = @{}, [string]$Size = '1366,860') { $script:a = Start-App $program $Folder $Env $theme $Size; [QaWin]::Move($a.Handle, $slot, 0); Start-Sleep -Milliseconds 250 }
function Shot([string]$Name) { Save-Shot $a (Join-Path $Out "$(if ($Job -like '*-*') { $theme } else { $group })-$Name.png") }
function Try-It([scriptblock]$Body) { try { & $Body } catch { "[$Job] $($_.Exception.Message) (satır $($_.InvocationInfo.ScriptLineNumber))" } }
# Düğme görünmüyorsa sayfayı aşağı kaydırıp yeniden arar.
function Press([string]$Name, [int]$Index = 0, [int]$Pause = 180) {
    for ($i = 0; $i -lt 14 -and @(Find-All $a $Name $CT::Button).Count -le $Index; $i++) { $c = [QaWin]::Client($a.Handle); [QaWin]::Wheel($a.Handle, [int]($c[0] * 0.6), [int]($c[1] * 0.7), -360); Start-Sleep -Milliseconds 250 }
    Click-Name $a $Name $CT::Button $Index $Pause
}
# Ekran değiştiren tıklama: beklenen öğe çıkana kadar en çok üç kez dener.
function Go-To([string]$Name, [string]$Expect) {
    foreach ($i in 1..3) { Click-Name $a $Name $CT::Button; for ($k = 0; $k -lt 12; $k++) { if (Test-Name $a $Expect) { return }; Start-Sleep -Milliseconds 80 } }
    throw "'$Name' tıklandı ama '$Expect' görünmedi"
}
function Get-Combos { @($a.Root.FindAll($Scope::Descendants, (New-Object System.Windows.Automation.PropertyCondition $UiaElement::ControlTypeProperty, $CT::ComboBox))) }
function Open-Combo([int]$Index) { $c = Center $a (Get-Combos)[$Index]; Click-At $a $c[0] $c[1] 250 }
function Pick([int]$Index, [int]$Down) { Open-Combo $Index; for ($i = 0; $i -lt $Down; $i++) { [QaWin]::Key($a.Handle, 0x28, 0x50) }; [QaWin]::Key($a.Handle, 0x0D, 0x1C); Start-Sleep -Milliseconds 250 }
function Esc { [QaWin]::Key($a.Handle, 0x1B, 1); Start-Sleep -Milliseconds 220 }
function Tab([int]$Count) { for ($i = 0; $i -lt $Count; $i++) { [QaWin]::Key($a.Handle, 0x09, 0x0F); Start-Sleep -Milliseconds 40 } }
function Go-Tab([int]$Index) { foreach ($n in $tabs[$Index]) { if (Test-Name $a $n) { Click-Name $a $n; return } }; throw "Sekme bulunamadı: $($tabs[$Index] -join ' / ')" }
# Sekme adları: her satırda kabul edilen adlar (ilk bulunan tıklanır).
$tabs = @(@('Dosya bilgileri', '1. Dosya bilgileri'), @('Taraflar', '2. Taraflar'), @('Teklif formu', '3. Teklif formu'), @('Ek belgeler', '4. Ek belgeler'), @('Uzlaştırma Raporu', '5. Uzlaştırma Raporu'))
switch ($group) {
    'ekran' {
        Open (Use-Data 'bos') @{} $big; Shot 'ilk-profil'; Try-It { Press 'Profili kaydet'; Shot 'ilk-profil-hata' }; Stop-App $a
        Open (Use-Data 'profil'); Shot 'ana-bos'; Stop-App $a
        Open (Use-Data 'belge'); Shot 'ana'
        Try-It { Press 'Yedekleme'; Shot 'yedek' }; Try-It { Press 'Profil'; Shot 'profil' }; Try-It { Press 'Ayarlar ve hakkında'; Shot 'hakkinda' }; Stop-App $a
    }
    'sekme' {
        $d = Use-Data 'belge'
        foreach ($t in 0..4) { Open $d @{ UZ_START_EDITOR = 1; UZ_START_TAB = $t } $big; Shot "sekme$t"; Try-It { [QaWin]::Wheel($a.Handle, 700, 600, -3000); Start-Sleep -Milliseconds 300; Shot "sekme$t-alt" }; Stop-App $a }
        Open $d @{ UZ_START_SCREEN = 'new' }; Try-It { Press 'Dosyayı kaydet'; Shot 'yeni-hata' }; Stop-App $a
    }
    'taraf' {
        Open (Use-Data 'belge') @{ UZ_START_EDITOR = 1; UZ_START_TAB = 1 } $big
        Try-It { Open-Combo 0; Shot 'taraf-liste-acik'; Esc }
        Try-It { Click-Name $a 'Efe Yıldız · Adli Süreçteki Çocuk'; Shot 'taraf-cocuk'; [QaWin]::Wheel($a.Handle, 600, 500, -1200); Start-Sleep -Milliseconds 300; Shot 'taraf-cocuk-alt'; [QaWin]::Wheel($a.Handle, 600, 500, 2400); Start-Sleep -Milliseconds 200 }
        Try-It { Click-Name $a 'Selin Avukat · Vekil'; Shot 'taraf-vekil' }
        Try-It { Press 'Zeynep Uzunsoyadlıoğlu — Sil'; Shot 'pencere-taraf-sil' }
        Stop-App $a
    }
    'pencere' {
        Open (Use-Data 'belge') @{ UZ_START_EDITOR = 1; UZ_START_TAB = 0 } $big
        Try-It { Press 'Tarih seç' 0 350; Shot 'takvim'; Esc }
        Try-It { Press 'Dosyayı sil'; Shot 'pencere-dosya-sil'; Press 'Vazgeç' }
        Try-It { Press 'Dosyayı kaydet'; Shot 'bildirim-basarili' }
        Try-It { Set-Text (Get-Edits $a)[0] '2026/999'; Shot 'kaydedilmedi'; Click-Name $a 'Anasayfa' $CT::Button; Shot 'pencere-ayril' }
        Stop-App $a
    }
    'belge' {
        $d = Use-Data 'belge'
        Open $d @{ UZ_START_EDITOR = 1; UZ_START_TAB = 3 } $big
        foreach ($i in 1..4) { Try-It { Pick 0 1; Shot "ek$i" } }
        Stop-App $a
        Open $d @{ UZ_START_EDITOR = 1; UZ_START_TAB = 4 } $big
        Try-It { Go-To 'Raporu oluştur' 'Üzerine yaz'; Start-Sleep -Milliseconds 300; Shot 'pencere-uzerine' }
        Try-It { Press 'Üzerine yaz' 0 500; Shot 'uretiliyor'; for ($i = 0; $i -lt 60 -and -not (Test-Name $a 'Kapat'); $i++) { Start-Sleep -Milliseconds 250 }; Shot 'pencere-sonuc' }
        Stop-App $a
    }
    'liste' {
        Open (Use-Data 'belge')
        Try-It { Set-Text (Get-Edits $a)[0] 'bulunmayan'; Shot 'ana-arama-bos'; Set-Text (Get-Edits $a)[0] '' }
        Try-It { Open-Combo 0; Shot 'ana-durum-acik'; Esc; Pick 0 2; Shot 'ana-tumu' }
        Try-It { Press 'Profil'; $e = Get-Edits $a; Set-Text $e[0] ''; Set-Text $e[1] '123'; Set-Text $e[3] '55'; Press 'Profili kaydet'; Shot 'profil-hata' }
        Stop-App $a; Open (Use-Data 'belge')
        Try-It { Go-To 'Yedekleme' 'Yedek oluştur'; Press 'Yedeği geri yükle'; Shot 'yedek-hata' }
        Stop-App $a
    }
    'durum' {
        Open (Use-Data 'belge')
        Try-It { Tab 2; Shot 'odak-menu'; Tab 5; Shot 'odak-ana' }
        Try-It { [QaWin]::Hover($a.Handle, 100, 230); Start-Sleep -Milliseconds 250; Shot 'ustunde-menu' }
        Try-It { foreach ($i in 1..3) { if (@(Find-All $a 'Kapalı').Count -eq 0) { Pick 0 2 } }; Set-Text (Get-Edits $a)[0] '2026/104'; Start-Sleep -Milliseconds 350; Press '2026/104 — Mala zarar verme'; Shot 'kapali0'; foreach ($i in 1..4) { Go-Tab $i; Shot "kapali$i" } }
        Stop-App $a
    }
    default {
        $v = @{ dar = @(640, 560, 1); orta = @(1024, 700, 1); genis = @(1900, 980, 1); o125 = @(1900, 980, 1.25); o150 = @(1900, 980, 1.5); o200 = @(1900, 980, 2) }[$group]
        $e = @{}; if ($v[2] -ne 1) { $e.SLINT_SCALE_FACTOR = $v[2].ToString([Globalization.CultureInfo]::InvariantCulture) }
        Open (Use-Data 'belge') $e '1000,700'
        [QaWin]::Move($a.Handle, 0, 0); [QaWin]::Size($a.Handle, $v[0], $v[1]); Start-Sleep -Milliseconds 400
        Shot 'ana'
        Try-It { Press 'Yedekleme'; Shot 'yedek' }; Try-It { Press 'Profil'; Shot 'profil' }
        Try-It { Go-To 'Anasayfa' 'Dosyalarda ara'; Set-Text (Get-Edits $a)[0] '2026/105'; Start-Sleep -Milliseconds 250; Go-To '2026/105 — Basit yaralama' 'Dosyayı kaydet'; Shot 'sekme0' }
        foreach ($i in 1..4) { Try-It { Go-Tab $i; Shot "sekme$i" } }
        Try-It { Go-Tab 0; Press 'Dosyayı sil'; Shot 'pencere-dosya-sil' }
        Stop-App $a
    }
}
