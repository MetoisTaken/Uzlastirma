#requires -Version 5.1
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [Parameter(Mandatory = $true)][string]$Data
)
. "$PSScriptRoot\qa-pencere-lib.ps1"

$Exe = (Resolve-Path -LiteralPath $Exe).Path
$Data = (Resolve-Path -LiteralPath $Data).Path
$work = Join-Path ([IO.Path]::GetTempPath()) ('uzl-erisim-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory $work | Out-Null
$program = Join-Path $work 'UzlastirmaSinama.exe'
Copy-Item -LiteralPath $Exe -Destination $program
$invoke = [System.Windows.Automation.InvokePattern]::Pattern
$value = [System.Windows.Automation.ValuePattern]::Pattern
$expand = [System.Windows.Automation.ExpandCollapsePattern]::Pattern
$toggle = [System.Windows.Automation.TogglePattern]::Pattern
$script:unnamed = 0
$script:unclickable = 0
$script:failures = 0
$script:app = $null

function Use-Data([string]$Name, [string]$CopyName = $Name) {
    $folder = Join-Path $work $CopyName
    Copy-Item -LiteralPath (Join-Path $Data $Name) -Destination $folder -Recurse
    $folder
}

function Open([string]$Folder, [hashtable]$Environment = @{}) {
    if ($script:app) { Stop-App $script:app }
    $script:app = Start-App $program $Folder $Environment 'light' '1366,980'
    $script:app
}

function Check-Screen($App, [string]$Screen) {
    $inputs = 0
    $buttons = 0
    foreach ($element in $App.Root.FindAll($Scope::Descendants, [System.Windows.Automation.Condition]::TrueCondition)) {
        $type = $element.Current.ControlType
        if ($type -in ($CT::Edit, $CT::ComboBox, $CT::CheckBox)) {
            $inputs++
            if ([string]::IsNullOrWhiteSpace($element.Current.Name)) {
                $script:unnamed++
                "  [HATA] Adsız alan: $Screen ($($type.ProgrammaticName))"
            }
            $required = if ($type -eq $CT::CheckBox) { $toggle } else { $value }
            $pattern = $null
            if ($element.Current.IsEnabled -and -not $element.TryGetCurrentPattern($required, [ref]$pattern)) {
                $script:failures++
                "  [HATA] UI Automation deseni eksik: $Screen / $($element.Current.Name)"
            }
        }
        if ($type -in ($CT::Button, $CT::TabItem, $CT::MenuItem) -and $element.Current.IsEnabled) {
            $buttons++
            $pattern = $null
            if (-not $element.TryGetCurrentPattern($invoke, [ref]$pattern)) {
                $script:unclickable++
                "  [HATA] Tetiklenemiyor: $Screen / $($element.Current.Name)"
            }
        }
    }
    "  $Screen — $inputs giriş, $buttons etkin düğme"
}

function Invoke-Name($App, [string]$Name, [string]$Expect, $Type = $CT::Button) {
    $element = Find-One $App $Name $Type
    $element.GetCurrentPattern($invoke).Invoke()
    $null = Find-One $App $Expect -Wait 2500
}

function Check-Value($App, [string]$Name, [string]$Text, [string]$Expected = $Text) {
    $element = Find-One $App $Name $CT::Edit
    $before = Get-Text $element
    Set-Text $element $Text
    if ((Get-Text $element) -ne $Expected) {
        $script:failures++
        "  [HATA] ValuePattern yazamadı: $Name"
    }
    Set-Text $element $before
}

function Check-Mask($App, [string]$Name, [string]$Initial, [int]$Position, [string]$Expected) {
    $element = Find-One $App $Name $CT::Edit
    $before = Get-Text $element
    Set-Text $element $Initial
    $center = Center $App $element
    Click-At $App $center[0] $center[1]
    [QaWin]::Key($App.Handle, 0x24, 0x47)
    for ($i = 0; $i -lt $Position; $i++) { [QaWin]::Key($App.Handle, 0x27, 0x4D) }
    [QaWin]::Key($App.Handle, 0x2E, 0x53)
    [QaWin]::Key($App.Handle, 0x36, 0x07)
    Start-Sleep -Milliseconds 220
    $actual = Get-Text $element
    if ($actual -ne $Expected) {
        $script:failures++
        "  [HATA] Maske imleci: $Name ($actual, beklenen $Expected)"
    } else { "  [tamam] Maske imleci: $Name" }
    Set-Text $element $before
}

# Pano kullanıcınındır; menü öğeleri burada çalıştırılmaz (src\inputs.rs testi bellekteki panoyla dener).
function Check-Menu($App, [string]$Name) {
    $element = Find-One $App $Name $CT::Edit
    $center = Center $App $element
    Click-At $App $center[0] $center[1]
    [QaWin]::RightClick($App.Handle, $center[0], $center[1])
    Start-Sleep -Milliseconds 400
    $items = [QaWin]::MenuItems($App.Id) -join ', '
    if ($items -ne 'Geri al, Yinele, Kes, Kopyala, Yapıştır, Tümünü seç') { $script:failures++; "  [HATA] Sağ tık menüsü: $items" }
    else { '  [tamam] Sağ tık menüsü açılıyor' }
    [QaWin]::Key($App.Handle, 0x1B, 1)
    Start-Sleep -Milliseconds 200
}

function Check-Combo($App, $Combo) {
    $before = Get-Text $Combo
    $control = $Combo.GetCurrentPattern($expand)
    $center = Center $App $Combo
    $Combo.SetFocus()
    [QaWin]::Wheel($App.Handle, $center[0], $center[1], -120)
    Start-Sleep -Milliseconds 160
    if ((Get-Text $Combo) -ne $before) {
        $script:failures++
        "  [HATA] Kapalı listenin değeri tekerlekle değişti"
    } else { '  [tamam] Kapalı listede tekerlek seçimi değiştirmedi' }

    $control.Expand()
    $null = Find-One $App 'Şüpheli' $CT::ListItem
    [QaWin]::Key($App.Handle, 0x23, 0x4F)
    [QaWin]::Key($App.Handle, 0x1B, 1)
    Start-Sleep -Milliseconds 180
    if ((Get-Text $Combo) -ne $before) {
        $script:failures++
        "  [HATA] Esc liste seçimini iptal etmedi"
    } else { '  [tamam] End ve Esc ile seçim korunuyor' }

    $control.Expand()
    $null = Find-One $App 'Şüpheli' $CT::ListItem
    [QaWin]::Key($App.Handle, 0x24, 0x47)
    [QaWin]::Key($App.Handle, 0x28, 0x50)
    [QaWin]::Key($App.Handle, 0x0D, 0x1C)
    Start-Sleep -Milliseconds 180
    if ((Get-Text $Combo) -ne 'Şüpheli') {
        $script:failures++
        "  [HATA] Home, aşağı ok ve Enter liste seçimini değiştirmedi"
    } else { '  [tamam] Home, aşağı ok ve Enter liste seçimi' }

    $control.Expand()
    $null = Find-One $App 'Şüpheli' $CT::ListItem
    [QaWin]::Key($App.Handle, 0x56, 0x2F)
    [QaWin]::Key($App.Handle, 0x0D, 0x1C)
    Start-Sleep -Milliseconds 180
    if ((Get-Text $Combo) -ne 'Vekil') {
        $script:failures++
        "  [HATA] Liste harfle Vekil satırına atlamadı"
    } else { '  [tamam] Liste harfle Vekil satırına atladı' }
}

try {
    $app = Open (Use-Data 'bos')
    $null = Find-One $app 'Profili kaydet'
    Check-Screen $app 'İlk kurulum'
    Check-Value $app 'Ad ve soyad' 'Çağrı Işık İnce'
    Check-Value $app 'Adres' "İkinci kat`r`nÇiğdem Sokak" "İkinci kat`r`nÇiğdem Sokak"
    Invoke-Name $app 'Profili kaydet' 'Ad ve soyad girin.'
    Check-Screen $app 'İlk kurulum hataları'

    $app = Open (Use-Data 'profil')
    $null = Find-One $app 'Dosyalarda ara'
    Check-Screen $app 'Boş anasayfa'
    $app = Open (Use-Data 'belge')
    $null = Find-One $app '2026/105 — Basit yaralama'
    Check-Screen $app 'Anasayfa'
    Invoke-Name $app 'Ayarlar ve hakkında' 'Üçüncü taraf lisansları'
    Check-Screen $app 'Ayarlar ve hakkında'
    Invoke-Name $app 'Anasayfa' '2026/105 — Basit yaralama'
    Invoke-Name $app 'Yedekleme' 'Yedek oluştur'
    Check-Screen $app 'Yedekleme'
    Invoke-Name $app 'Profil' 'Profili kaydet'
    Check-Screen $app 'Profil'
    Check-Menu $app 'Ad ve soyad'
    Check-Mask $app 'T.C. kimlik numarası' '10000000146' 1 '16000000146'
    Check-Mask $app 'Telefon' '0532 123 45 67' 1 '0632 123 45 67'
    Check-Mask $app 'IBAN' 'TR12 3456 7890 1234 5678 9012 34' 3 'TR16 3456 7890 1234 5678 9012 34'
    # Maske denemesi profili değiştirdi; kayıt sorusuna takılmamak için program yeniden açılır.
    $app = Open (Join-Path $work 'belge')
    Invoke-Name $app '2026/105 — Basit yaralama' 'Dosyayı kaydet'
    Check-Screen $app 'Dosya bilgileri'
    Check-Mask $app 'Görevlendirme tarihi' '10.12.2026' 1 '16.12.2026'

    Invoke-Name $app 'Tarih seç' 'Önceki ay'
    Check-Screen $app 'Takvim'
    [QaWin]::Key($app.Handle, 0x1B, 1)
    Start-Sleep -Milliseconds 120
    Invoke-Name $app 'Dosyayı sil' 'Vazgeç'
    Check-Screen $app 'Dosya silme onayı'
    Invoke-Name $app 'Vazgeç' 'Dosyayı kaydet'

    Invoke-Name $app 'Taraflar' 'Dosyadaki rolü'
    Check-Screen $app 'Taraflar'
    $combo = Find-One $app 'Dosyadaki rolü' $CT::ComboBox
    $combo.GetCurrentPattern($expand).Expand()
    $null = Find-One $app 'Şüpheli' $CT::ListItem
    Check-Screen $app 'Taraf rol listesi'
    [QaWin]::Key($app.Handle, 0x1B, 1)
    Start-Sleep -Milliseconds 120
    Check-Combo $app $combo
    Invoke-Name $app 'Teklif formu' 'Teklifleri oluştur'
    Check-Screen $app 'Teklif formu'
    Invoke-Name $app 'Ek belgeler' 'Belge türü'
    Check-Screen $app 'Ek belgeler'
    Invoke-Name $app 'Uzlaştırma Raporu' 'Sürecin anlatımı'
    Check-Screen $app 'Uzlaştırma Raporu'
    Check-Value $app 'Sürecin anlatımı' 'Taraflarla görüşüldü.'

    $bad = Use-Data 'belge' 'bozuk'
    [IO.File]::WriteAllBytes((Join-Path $bad 'Veriler\data\uzlastirma.db'), [byte[]](1, 2, 3))
    $app = Open $bad
    $null = Find-One $app 'Kayıtlar okunamadı'
    Check-Screen $app 'Kayıt kurtarma'
} catch {
    $script:failures++
    "  [HATA] $($_.Exception.Message) (satır $($_.InvocationInfo.ScriptLineNumber))"
} finally {
    if ($script:app) { Stop-App $script:app }
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}

"$script:unnamed adsız giriş kutusu, $script:unclickable tetiklenemeyen düğme, $script:failures diğer hata"
exit ([int](($script:unnamed + $script:unclickable + $script:failures) -gt 0))
