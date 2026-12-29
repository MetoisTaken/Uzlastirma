#requires -Version 5.1
<#
  qa-veri-guvenligi.ps1 — Veri kaybı düzeltmelerini gerçek pencerede dener.
  Fareyi ve klavyeyi ele geçirmez, kullanıcının kayıtlarına dokunmaz: her senaryo geçici
  klasörde uydurma kayıtların kopyasıyla çalışır.
  Kullanım: powershell -ExecutionPolicy Bypass -File scripts\qa-veri-guvenligi.ps1 [-Exe <exe>] [-Data <hazır örnek kayıt klasörü>] [-Only <senaryo adından bir parça>]
#>
param([string]$Exe = '', [string]$Data = '', [string]$Shots = '', [string]$Only = '')
. "$PSScriptRoot\qa-pencere-lib.ps1"
$root = Split-Path -Parent $PSScriptRoot
if (-not $Exe) { $Exe = Join-Path $root 'target\release\Uzlastirma.exe' }
$work = Join-Path ([IO.Path]::GetTempPath()) ('uzl-qa-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory $work | Out-Null
$app = Join-Path $work 'UzlastirmaSinama.exe'
Copy-Item $Exe $app
if (-not $Data) {
    $Data = Join-Path $work 'ornek'
    $env:CARGO_BUILD_JOBS = '6'
    & cargo run -q --manifest-path (Join-Path $root 'Cargo.toml') -p uzlastirma-app-core --example ornek_veri -- $Data (Join-Path $root 'templates') belge
    if ($LASTEXITCODE -ne 0) { throw 'Örnek kayıtlar üretilemedi' }
}
$script:Failed = 0; $script:Count = 0; $script:Open = @()
function Check([string]$Name, [bool]$Ok, [string]$Detail = '') {
    $script:Count++
    if ($Ok) { "  [tamam] $Name" } else { $script:Failed++; "  [HATA]  $Name $Detail" }
}
function Get-Hash([string]$Path) { $sha = [Security.Cryptography.SHA256]::Create(); [BitConverter]::ToString($sha.ComputeHash([IO.File]::ReadAllBytes($Path))) }
function New-Data([string]$Name) { $t = Join-Path $work $Name; Copy-Item -Recurse $Data $t; $t }
function Open-Editor([string]$Folder, [int]$Tab = 0) { Open-App $Folder @{ UZ_START_EDITOR = 1; UZ_START_TAB = $Tab } }
function Open-App([string]$Folder, [hashtable]$Env = @{}) { $a = Start-App $app $Folder $Env; [QaWin]::Move($a.Handle, 20, 0); Start-Sleep -Milliseconds 250; $script:Open += $a; $a }
function Open-Window([string]$Folder, [hashtable]$Env = @{}, [string]$Size = '1366,860', [switch]$PreservePreferences) {
    $a = Start-App $app $Folder $Env -Size $Size -PreservePreferences:$PreservePreferences
    $script:Open += $a
    $a
}
function Wait-Until([scriptblock]$Test, [int]$Seconds = 5) {
    $until = (Get-Date).AddSeconds($Seconds)
    do { if (& $Test) { return $true }; Start-Sleep -Milliseconds 80 } while ((Get-Date) -lt $until)
    $false
}
function Wait-Exit($a, [int]$Seconds = 5) { $a.Process.WaitForExit($Seconds * 1000) }
# Düğme pencerenin altında ya da görünüm dışında kaldıysa sayfa kaydırılır; pencere dışına tıklanmaz.
function Press($a, [string]$Name, [int]$Index = 0) {
    $size = [QaWin]::Client($a.Handle)
    for ($i = 0; $i -lt 14; $i++) {
        $found = @(Find-All $a $Name $CT::Button)
        if ($found.Count -gt $Index) {
            $y = (Center $a $found[$Index])[1]
            if ($y -le $size[1] - 24 -and $y -ge 16) { break }
            $delta = if ($y -gt $size[1] - 24) { -240 } else { 240 }
            [QaWin]::Wheel($a.Handle, [int]($size[0] * 0.6), [int]($size[1] * 0.5), $delta); Start-Sleep -Milliseconds 200
        } else {
            [QaWin]::Wheel($a.Handle, [int]($size[0] * 0.6), [int]($size[1] * 0.5), -360); Start-Sleep -Milliseconds 200
        }
    }
    Click-Name $a $Name $CT::Button $Index
}
function Get-Names($a, [string]$Pattern, $Type = $null) {
    $condition = if ($Type) { New-Object System.Windows.Automation.PropertyCondition $UiaElement::ControlTypeProperty, $Type } else { [System.Windows.Automation.Condition]::TrueCondition }
    @($a.Root.FindAll($Scope::Descendants, $condition) | ForEach-Object { $_.Current.Name } | Where-Object { $_ -match $Pattern })
}
function Get-Combos($a) { @($a.Root.FindAll($Scope::Descendants, (New-Object System.Windows.Automation.PropertyCondition $UiaElement::ControlTypeProperty, $CT::ComboBox))) }
function Combo($a, [int]$Index) {
    $all = Get-Combos $a
    Get-Text $all[$Index]
}
function Pick-Next($a, [int]$Index, [int]$Key) {
    $all = Get-Combos $a
    $c = Center $a $all[$Index]; Click-At $a $c[0] $c[1]
    [QaWin]::Key($a.Handle, $Key, 0); [QaWin]::Key($a.Handle, 0x0D, 0x1C); Start-Sleep -Milliseconds 300
}
function Shot($a, [string]$Name) { if ($Shots) { New-Item -ItemType Directory -Force $Shots | Out-Null; Save-Shot $a (Join-Path $Shots "$Name.png") } }
function Restore($a, [string]$Folder) {
    # Tek tıklama nadiren kaybolur; ekran açılana kadar yinelenir.
    foreach ($i in 1..3) { Press $a 'Yedekten geri yükle'; if (Wait-Until { Test-Name $a 'Yedek oluştur' } 2) { break } }
    $size = [QaWin]::Client($a.Handle)
    for ($i = 0; $i -lt 8 -and -not (Test-Name $a 'Yedeği geri yükle'); $i++) {
        [QaWin]::Wheel($a.Handle, [int]($size[0] * 0.6), [int]($size[1] * 0.5), -240); Start-Sleep -Milliseconds 180
    }
    # Kayıtları içeren örnek yedek: elle alınanların en eskisi.
    Set-Text (Get-Edits $a)[0] (Get-ChildItem (Join-Path $Folder 'Veriler\backups') -Filter '*manual*.zip' | Sort-Object Name)[0].FullName
    Press $a 'Yedeği geri yükle'
    if (-not (Wait-Until { Test-Name $a 'Yedek geri yüklensin mi?' } 3)) { throw 'Geri yükleme onayı açılmadı' }
    Press $a 'Vazgeç'
    Check 'Vazgeçince geri yükleme onayı kapanır' (-not (Test-Name $a 'Yedek geri yüklensin mi?'))
    Press $a 'Yedeği geri yükle'
    Shot $a 'geri-yukleme-onayi'
    Press $a 'Geri yükle'
    Wait-Until { Test-Path (Join-Path $Folder 'Veriler\data\uzlastirma.db') } 8 | Out-Null
    Shot $a 'geri-yuklendi'
    Click-Name $a 'Anasayfa'
}
function Scenario([string]$Name, [scriptblock]$Body) {
    if ($Only -and $Name -notlike "*$Only*") { return }
    $Name
    try { & $Body } catch { $script:Failed++; "  [HATA]  Senaryo yarıda kaldı: $($_.Exception.Message) (satır $($_.InvocationInfo.ScriptLineNumber))" }
    foreach ($a in $script:Open) { Stop-App $a }
    $script:Open = @()
}

Scenario 'Yazılanlar sekme değişiminde ve vazgeçilen silmede korunur' {
    $a = Open-Editor (New-Data 'sekme')
    Set-Text (Get-Edits $a)[0] '2026/777'
    Click-Name $a 'Taraflar'; Click-Name $a 'Dosya bilgileri'
    Check 'Sekme değişince numara duruyor' ((Get-Text (Get-Edits $a)[0]) -eq '2026/777')
    Press $a 'Dosyayı sil'; Press $a 'Vazgeç'
    Check 'Silmekten vazgeçince numara duruyor' ((Get-Text (Get-Edits $a)[0]) -eq '2026/777')
}
Scenario 'Taraf formu sekme değişiminde ve dosya kaydında korunur' {
    $a = Open-Editor (New-Data 'form') 1
    Set-Text (Get-Edits $a)[0] 'Deneme'
    Click-Name $a 'Uzlaştırma Raporu'; Click-Name $a 'Taraflar'
    Check 'Rapor sekmesine gidip dönünce ad duruyor' ((Get-Text (Get-Edits $a)[0]) -eq 'Deneme')
    Press $a 'Mehmet Yıldız — Sil'; Press $a 'Vazgeç'
    Check 'Taraf silmekten vazgeçince ad duruyor' ((Get-Text (Get-Edits $a)[0]) -eq 'Deneme')
    Press $a 'Dosyayı kaydet'
    Check 'Dosya kaydedilince ad duruyor' ((Get-Text (Get-Edits $a)[0]) -eq 'Deneme')
    Check 'Formun eklenmediği söyleniyor' (Test-Name $a 'Dosya kaydedildi. Taraflar bölümündeki form henüz eklenmedi.')
}
Scenario 'Soruşturma ve kovuşturma numaraları karışmaz' {
    $a = Open-Editor (New-Data 'tur')
    $before = Get-Text (Get-Edits $a)[1]
    Pick-Next $a 1 0x28
    Check 'Tür değişti' ((Combo $a 1) -eq 'Kovuşturma') (Combo $a 1)
    Check 'Kovuşturmada etiket Mahkeme Adı ve Esası' (Test-Name $a 'Mahkeme Adı ve Esası')
    Check 'Soruşturma numarası öbür türe geçmedi' ((Get-Text (Get-Edits $a)[1]) -eq '')
    Set-Text (Get-Edits $a)[1] 'Deneme Mah. 2026/1'
    Pick-Next $a 1 0x26
    Check 'Geri dönünce soruşturma numarası duruyor' ((Get-Text (Get-Edits $a)[1]) -eq $before) (Get-Text (Get-Edits $a)[1])
    Pick-Next $a 1 0x28
    Check 'Kovuşturma numarası da duruyor' ((Get-Text (Get-Edits $a)[1]) -eq 'Deneme Mah. 2026/1')
}
Scenario 'Pencere kapatılırken kaydedilmemiş iş sorulur' {
    $d = New-Data 'kapat'; $a = Open-Editor $d
    Set-Text (Get-Edits $a)[0] '2026/777'
    [QaWin]::Close($a.Handle)
    Check 'Soru soruldu, program açık' ((Wait-Until { Test-Name $a 'Kaydet ve çık' } 3) -and -not $a.Process.HasExited)
    Shot $a 'kapat-sorusu'
    Press $a 'Vazgeç'
    Check 'Vazgeçince numara duruyor' ((Get-Text (Get-Edits $a)[0]) -eq '2026/777')
    Set-Text (Get-Edits $a)[0] ''
    [QaWin]::Close($a.Handle); Press $a 'Kaydet ve çık'
    Check 'Zorunlu alan boşken kaydedip çıkmaz' ((-not $a.Process.HasExited) -and (Test-Name $a 'Uzlaştırma numarasını girin.'))
    [QaWin]::Close($a.Handle); Press $a 'Kaydetmeden çık'
    Check 'Kaydetmeden çıkınca kapandı' (Wait-Exit $a)
    $a = Open-App $d
    Check 'Kaydedilmeyen numara kayda girmedi' ((Test-Name $a '2026/105') -and -not (Test-Name $a '2026/777'))
    Stop-App $a
    $a = Open-Editor $d
    Set-Text (Get-Edits $a)[0] '2026/778'
    [QaWin]::Close($a.Handle); Press $a 'Kaydet ve çık'
    Check 'Kaydedip çıkınca kapandı' (Wait-Exit $a)
    $a = Open-App $d
    Check 'Kaydedilen numara listede' (Test-Name $a '2026/778')
    [QaWin]::Close($a.Handle)
    Check 'Değişiklik yokken soru sormadan kapanır' (Wait-Exit $a)
}
Scenario 'Taraf formunda yazılanlar sorulmadan silinmez' {
    $a = Open-Editor (New-Data 'taraf') 1
    Set-Text (Get-Edits $a)[0] 'Deneme'; Set-Text (Get-Edits $a)[1] 'Kişi'
    Click-Name $a 'Mehmet Yıldız · Şüpheli'
    Check 'Başka kişi açılırken soru soruldu' (Test-Name $a 'Taraf formu kaydedilmedi')
    Shot $a 'taraf-sorusu'
    Press $a 'Vazgeç'
    Check 'Vazgeçince form duruyor' ((Get-Text (Get-Edits $a)[0]) -eq 'Deneme')
    Press $a 'Zeynep Uzunsoyadlıoğlu — Sil'; Press $a 'Evet, sil'
    Check 'Başka kişi silinince form duruyor' ((Get-Text (Get-Edits $a)[0]) -eq 'Deneme')
    Click-Name $a 'Mehmet Yıldız · Şüpheli'; Press $a 'Kaydetmeden devam et'
    Check 'Onaylanınca seçilen kişi açıldı' ((Get-Text (Get-Edits $a)[0]) -eq 'Mehmet')
}
Scenario 'Seçilmemiş liste, ilk seçeneği seçilmiş gibi göstermez' {
    $a = Open-App (New-Data 'liste') @{ UZ_START_SCREEN = 'new' }
    Check 'Yeni dosyada kurum seçili değil' ((Combo $a 0) -eq 'Adli kurum seçin') (Combo $a 0)
    Click-Name $a 'Taraflar'; Click-Name $a 'Dosya bilgileri'
    Check 'Sekme değişince de seçili değil' ((Combo $a 0) -eq 'Adli kurum seçin') (Combo $a 0)
    Shot $a 'liste-bos'
    Stop-App $a
    $a = Open-Editor (New-Data 'liste2')
    Check 'Kayıtlı kurum doğru gösteriliyor' ((Combo $a 0) -eq 'Küçükçekmece') (Combo $a 0)
    Check 'Kayıtlı sonuç doğru gösteriliyor' ((Combo $a 2) -eq 'UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.') (Combo $a 2)
}
Scenario 'Okunamayan veritabanı kurtarma ekranı açar ve değiştirilmez' {
    $d = New-Data 'bozuk'; $db = Join-Path $d 'Veriler\data\uzlastirma.db'
    $good = [IO.File]::ReadAllBytes($db)
    [IO.File]::WriteAllBytes($db, [Text.Encoding]::ASCII.GetBytes('bozuk veritabani ' * 400))
    $bad = (Get-Hash $db)
    $a = Open-App $d
    Check 'Kurtarma ekranı açıldı' (Test-Name $a 'Kayıtlar okunamadı')
    Shot $a 'kurtarma'
    Press $a 'Yeniden dene'
    Check 'Bozuk dosyaya dokunulmadı' ((Get-Hash $db) -eq $bad)
    Restore $a $d
    Check 'Bozuk veritabanı yedekten geri getirildi' (Wait-Until { Test-Name $a '2026/105' } 8)
    Stop-App $a
    [IO.File]::WriteAllBytes($db, [Text.Encoding]::ASCII.GetBytes('bozuk veritabani ' * 400))
    $a = Open-App $d
    [IO.File]::WriteAllBytes($db, $good)
    Press $a 'Yeniden dene'
    Check 'Dosya düzelince kayıtlar geldi' (Wait-Until { Test-Name $a '2026/105' } 3)
    Stop-App $a
    Remove-Item $db
    $a = Open-App $d
    Check 'Veritabanı kaybolunca boş kayıt açılmadı' ((Test-Name $a 'Kayıtlar okunamadı') -and -not (Test-Path $db))
    Restore $a $d
    Check 'Kaybolan veritabanı yedekten geri getirildi' (Wait-Until { Test-Name $a '2026/105' } 8)
    Shot $a 'kurtarma-sonrasi'
}
Scenario 'Aynı kayıtlar için tek pencere açılır' {
    $d = New-Data 'tek'; $a = Open-App $d
    $second = Start-Process $app -ArgumentList "--data-dir `"$d`"" -PassThru
    Check 'İkinci başlatma kendiliğinden kapandı' ($second.WaitForExit(4000) -and -not $a.Process.HasExited)
    $b = Open-App (New-Data 'tek2')
    Check 'Başka kayıt klasörü ayrıca açılabilir' (-not $a.Process.HasExited -and -not $b.Process.HasExited)
}

Scenario 'Yedek denetimi ve belge açma hatası rapor metnini değiştirmez' {
    $d = New-Data 'rapor-yedek'
    $a = Open-App $d @{ UZ_START_EDITOR = 1; UZ_START_TAB = 4; UZ_QA_BACKUP_INTERVAL_MS = 1500 }
    $text = 'Deneme süreci görüşülerek tamamlandı.'
    Set-Text (Find-One $a 'Sürecin anlatımı' $CT::Edit) $text
    $marker = Join-Path $d 'Veriler\backups\last-auto-backup.txt'
    $expired = '2000-01-01T00:00:00+00:00'
    [IO.File]::WriteAllText($marker, $expired)
    Check 'Açık pencerenin zamanlayıcısı yedeği aldı' (Wait-Until { try { [IO.File]::ReadAllText($marker) -ne $expired } catch [IO.IOException] { $false } })
    Check 'Otomatik yedekten sonra anlatım duruyor' ((Get-Text (Find-One $a 'Sürecin anlatımı' $CT::Edit)) -eq $text)

    $pdf = Get-ChildItem (Join-Path $d 'Dosyalar') -Recurse -Filter 'Uzlastirma_Raporu.pdf' | Select-Object -First 1
    Remove-Item -LiteralPath $pdf.FullName
    Press $a "Uzlaştırma Raporu · Uzlastirma_Raporu.docx — PDF'yi aç"
    $message = 'Belge artık dosya klasöründe bulunmuyor. Gerekirse yeniden üretin.'
    Check 'Kayıp PDF için anlaşılır hata gösteriliyor' (Test-Name $a $message)
    Check 'Belge açma hatasından sonra anlatım duruyor' ((Get-Text (Find-One $a 'Sürecin anlatımı' $CT::Edit)) -eq $text)
    Start-Sleep -Milliseconds 7300
    Check 'Hata yedi saniye sonra hâlâ ekranda' (Test-Name $a $message)
    Click-Name $a 'Bildirimi kapat'
    Check 'Hata elle kapatılabiliyor' (-not (Test-Name $a $message))
    Press $a 'Dosyayı kaydet'
    Check 'Dosya kaydı rapor metnini de kaydediyor' (Test-Name $a 'Dosya kaydedildi.')
    Check 'Başarı bildirimi kendiliğinden kapanıyor' (Wait-Until { -not (Test-Name $a 'Dosya kaydedildi.') } 8)
    [QaWin]::Close($a.Handle)
    Check 'Dosya kaydedildikten sonra pencere doğrudan kapanıyor' (Wait-Exit $a)
    $a = Open-Editor $d 4
    Check 'Anlatım kaydedilip yeniden açılabiliyor' ((Get-Text (Find-One $a 'Sürecin anlatımı' $CT::Edit)) -eq $text)
}

Scenario 'Profil formuna yazılanlar sekme tıklamasında ve ayrılmada korunur' {
    $a = Open-App (New-Data 'profil-form') @{ UZ_START_SCREEN = 'profile' }
    Set-Text (Get-Edits $a)[0] 'Yeni Uzlaştırmacı'
    Press $a 'Profil'
    Check 'Profil düğmesine tekrar basınca yazılan ad duruyor' ((Get-Text (Get-Edits $a)[0]) -eq 'Yeni Uzlaştırmacı')
    Press $a 'Anasayfa'
    Check 'Profilde kaydedilmemiş iş varken ayrılmadan soruluyor' (Wait-Until { Test-Name $a 'Kaydet ve çık' } 3)
    Press $a 'Vazgeç'
    Check 'Vazgeçince profildeki ad duruyor' ((Get-Text (Get-Edits $a)[0]) -eq 'Yeni Uzlaştırmacı')
    Press $a 'Anasayfa'
    Press $a 'Kaydetmeden çık'
    Check 'Kaydetmeden çıkınca anasayfaya dönüldü' (Wait-Until { Test-Name $a '2026/105' } 3)
}

Scenario 'Ek belge formuna yazılan bilgiler sorulmadan temizlenmez' {
    $a = Open-Editor (New-Data 'ek-belge-formu') 3
    Pick-Next $a 0 0x28
    Pick-Next $a 0 0x28
    Check 'SEGBİS dilekçesi seçildi' ((Combo $a 0) -eq 'SEGBİS dilekçesi') (Combo $a 0)
    $prison = 'Örnek Ceza İnfaz Kurumu'
    Set-Text (Get-Edits $a)[0] $prison
    [QaWin]::Close($a.Handle)
    Check 'Ek belge formu için çıkmadan önce soru soruldu' (Wait-Until { Test-Name $a 'Çıkarsanız ek belge formunda yazdığınız bilgiler temizlenecek.' } 3)
    Press $a 'Vazgeç'
    Check 'Vazgeçince ek belge alanı duruyor' ((Get-Text (Get-Edits $a)[0]) -eq $prison)
    [QaWin]::Close($a.Handle)
    Press $a 'Kaydetmeden çık'
    Check 'Onay verilince pencere kapandı' (Wait-Exit $a)
}

Scenario 'Boşluk, &, %, ^ ve Türkçe harf bulunan dosya klasörü açılır' {
    $d = New-Data 'İş dosyası & % ^ öğe'
    $a = Open-Editor $d
    $folder = (Get-ChildItem (Join-Path $d 'Dosyalar') -Directory | Where-Object Name -like '*2026-105' | Select-Object -First 1).FullName
    $shell = New-Object -ComObject Shell.Application
    $previous = @($shell.Windows() | ForEach-Object { $_.HWND })
    Press $a 'Klasöre git'
    $opened = Wait-Until {
        $found = @($shell.Windows() | Where-Object { $_.Document.Folder.Self.Path -eq $folder })
        $found.Count -gt 0
    }
    Check 'Windows Gezgini tam yolu açtı' $opened
    foreach ($window in $shell.Windows()) {
        if ($window.HWND -notin $previous -and $window.Document.Folder.Self.Path -eq $folder) { $window.Quit() }
    }
}

Scenario 'Pencere ilk açılışta dört ölçekte çalışma alanına sığar' {
    $d = New-Data 'olcek'
    foreach ($scale in '1', '1.25', '1.5', '2') {
        $a = Open-Window $d @{ SLINT_SCALE_FACTOR = $scale }
        $b = [QaWin]::Bounds($a.Handle); $w = [QaWin]::WorkArea($a.Handle)
        $fits = $b.L -ge $w.L -and $b.T -ge $w.T -and $b.R -le $w.R -and $b.B -le $w.B
        $centered = [Math]::Abs(($b.L - $w.L) - ($w.R - $b.R)) -le 12 -and [Math]::Abs(($b.T - $w.T) - ($w.B - $b.B)) -le 12
        Check "$scale ölçeğinde pencere sığıyor ve ortalı" ($fits -and $centered) "Pencere $($b.L),$($b.T),$($b.R),$($b.B) · Alan $($w.L),$($w.T),$($w.R),$($w.B)"
        Stop-App $a
    }
}

Scenario 'Yerleşim, ekranı kapla durumu ve eski tercihler korunur' {
    $d = New-Data 'yerlesim'
    $prefs = Join-Path $d 'Veriler'
    $oldDir = Split-Path $app
    [IO.File]::WriteAllText((Join-Path $oldDir '.uzlastirma-theme'), 'dark')
    [IO.File]::WriteAllText((Join-Path $oldDir '.uzlastirma-window'), '640,560')
    $a = Open-Window $d @{ SLINT_SCALE_FACTOR = '1' } -PreservePreferences
    Check 'Eski ayarlar Veriler klasörüne taşındı' ((Test-Path (Join-Path $prefs '.uzlastirma-theme')) -and (Test-Path (Join-Path $prefs '.uzlastirma-window')) -and -not (Test-Path (Join-Path $oldDir '.uzlastirma-theme')) -and -not (Test-Path (Join-Path $oldDir '.uzlastirma-window')))
    Check 'İlk karede koyu başlık çubuğu seçili' ([QaWin]::ImmersiveDarkMode($a.Handle) -eq 1)
    Check '640×560 pencerede korunuyor' (([QaWin]::Client($a.Handle) -join ',') -eq '640,560')
    $w = [QaWin]::WorkArea($a.Handle)
    [QaWin]::Move($a.Handle, $w.L + 195, $w.T + 120)
    [QaWin]::Maximize($a.Handle)
    Check 'Pencere ekranı kapladı' (Wait-Until { [QaWin]::IsZoomed($a.Handle) })
    [QaWin]::Close($a.Handle)
    Check 'Yerleşimi kapanırken kaydetti' ((Wait-Exit $a) -and ((Get-Content (Join-Path $prefs '.uzlastirma-window')) -eq "640,560,$($w.L + 195),$($w.T + 120),1"))
    $a = Open-Window $d @{ SLINT_SCALE_FACTOR = '1' } -PreservePreferences
    Check 'Pencere ekranı kaplayarak açıldı' ([QaWin]::IsZoomed($a.Handle))
    [QaWin]::Restore($a.Handle)
    Check 'Normal boyut geri geldi' (Wait-Until { ([QaWin]::Client($a.Handle) -join ',') -eq '640,560' })
    $b = [QaWin]::Bounds($a.Handle)
    Check 'Normal konum geri geldi' ([Math]::Abs($b.L - ($w.L + 195)) -le 12 -and [Math]::Abs($b.T - ($w.T + 120)) -le 12)
    Stop-App $a
    # Program bu dosyaları gizler; .NET gizli dosyanın üzerine yazamaz.
    Get-ChildItem -LiteralPath $prefs -Force -Filter '.uzlastirma-*' | ForEach-Object { $_.Attributes = 'Normal' }
    [IO.File]::WriteAllText((Join-Path $prefs '.uzlastirma-window'), '1024,700,99999,99999,0')
    [IO.File]::WriteAllText((Join-Path $prefs '.uzlastirma-theme'), 'light')
    $a = Open-Window $d @{ SLINT_SCALE_FACTOR = '1' } -PreservePreferences
    $b = [QaWin]::Bounds($a.Handle); $w = [QaWin]::WorkArea($a.Handle)
    Check 'Bağlı olmayan ekrandaki konum çalışma alanına alındı' ($b.L -ge $w.L -and $b.T -ge $w.T -and $b.R -le $w.R -and $b.B -le $w.B)
    Check 'Açık tema ilk başlık çubuğunda doğru' ([QaWin]::ImmersiveDarkMode($a.Handle) -eq 0)
    Press $a 'Tema: Açık'
    Check 'Tema menüsü Windows, Açık ve Koyu seçeneklerini gösterir' ((Test-Name $a 'Windows') -and (Test-Name $a 'Açık') -and (Test-Name $a 'Koyu'))
    Press $a 'Koyu'
    Check 'Tema değiştirilince başlık çubuğu da kararır' (Wait-Until { [QaWin]::ImmersiveDarkMode($a.Handle) -eq 1 } 3)
}

function Get-Outputs([string]$Folder) { @(Get-ChildItem (Join-Path $Folder 'Dosyalar') -Recurse -Force | ForEach-Object { if ($_.PSIsContainer) { $_.FullName } else { "$($_.FullName) $(Get-Hash $_.FullName)" } }) -join "`n" }
function Start-Offers($a) {
    Press $a 'Teklifleri oluştur'
    if (Wait-Until { Test-Name $a 'Üzerine yaz' } 1) { Press $a 'Üzerine yaz' }
    Wait-Until { @($a.Root.FindAll($Scope::Descendants, [System.Windows.Automation.Condition]::TrueCondition) | Where-Object { $_.Current.Name -match '^2 / \d+ belge hazırlanıyor$' }).Count -gt 0 } 6
}
Scenario 'Belge üretilirken ekran çalışır; iptal ve kapatma eski belgeleri korur' {
    $d = New-Data 'uretim'
    $a = Open-App $d @{ UZ_START_EDITOR = 1; UZ_START_TAB = 2; UZ_QA_GENERATION_PAUSE_MS = 2500 }
    $before = Get-Outputs $d
    Check 'Kaçıncı belgenin hazırlandığı görünüyor' (Start-Offers $a)
    Shot $a 'uretim'
    Check 'Üretim sürerken ikinci üretim düğmesi kapalı' (-not (Find-One $a 'Teklifleri oluştur' $CT::Button).Current.IsEnabled)
    [QaWin]::Close($a.Handle)
    Check 'Kapatınca üretimin süreceği soruluyor' ((Wait-Until { Test-Name $a 'İptal et ve çık' } 3) -and -not $a.Process.HasExited)
    Shot $a 'uretimde-kapatma'
    Press $a 'Beklemeye devam et'
    Click-Name $a 'Belge hazırlamayı iptal et'
    Check 'İptal bildiriliyor' (Wait-Until { Test-Name $a 'Belge üretimi iptal edildi.' } 5)
    Check 'İptalden sonra eski belgeler aynı, taslak kalmadı' ((Get-Outputs $d) -eq $before)
    $null = Start-Offers $a
    Click-Name $a 'Dosya bilgileri'
    Set-Text (Get-Edits $a)[0] '2026/779'
    Check 'Üretim sürerken alana yazılabiliyor' (((Get-Text (Get-Edits $a)[0]) -eq '2026/779') -and (Test-Name $a 'Belge hazırlamayı iptal et'))
    [QaWin]::Close($a.Handle); Press $a 'İptal et ve çık'
    Check 'İptalden sonra kaydedilmemiş iş ayrıca soruluyor' (Wait-Until { Test-Name $a 'Kaydet ve çık' } 5)
    Press $a 'Kaydetmeden çık'
    Check 'Üretim iptal edilip program kapandı' (Wait-Exit $a)
    Check 'Kapatmadan sonra eski belgeler aynı, taslak kalmadı' ((Get-Outputs $d) -eq $before)
    Check 'Kapanınca PDF alt süreci kalmadı' (@(Get-Process UzlastirmaSinama -ErrorAction SilentlyContinue).Count -eq 0)
}
Scenario 'Ek süre sorulmadan kaldırılmaz' {
    $a = Open-Editor (New-Data 'ek-sure') 3
    Press $a 'Ek süreyi kaldır'
    Check 'Kaldırmadan önce soruluyor' (Test-Name $a 'Vazgeç')
    Shot $a 'ek-sure-sorusu'
    [QaWin]::Key($a.Handle, 0x0D, 0x1C); Start-Sleep -Milliseconds 200
    Check 'Enter vazgeçer, ek süre durur' (-not (Test-Name $a 'Vazgeç') -and (Test-Name $a 'Ek süreyi kaldır'))
    Press $a 'Ek süreyi kaldır'; Press $a 'Ek süreyi kaldır' 1
    Check 'Onaylanınca ek süre kaldırıldı' (Wait-Until { -not (Test-Name $a 'Ek süreyi kaldır') } 3)
}
Scenario 'Kısayollar: Ctrl+S kaydeder, kaydedilmemiş değişiklik varken Esc sorar' {
    $d = New-Data 'kisayol'
    $a = Open-Editor $d
    Check 'Başlangıçta Kaydedilmedi göstergesi yok' (-not (Test-Name $a 'Kaydedilmedi'))
    Set-Text (Get-Edits $a)[0] '2026/888'
    Check 'Değişiklik yapılınca Kaydedilmedi görünür' (Wait-Until { Test-Name $a 'Kaydedilmedi' } 3)
    [QaWin]::Key($a.Handle, 0x1B, 1)
    Check 'Kaydedilmemişken Esc ayrılma sorusu açar' (Wait-Until { Test-Name $a 'Kaydet ve çık' } 3)
    Press $a 'Vazgeç'
    Check 'Vazgeçince düzenleyicide kalır ve değer durur' ((Get-Text (Get-Edits $a)[0]) -eq '2026/888')
    # Metin kutusunun içine tıklayıp odaklan ve Ctrl+S ile kaydet
    $edit = (Get-Edits $a)[0]
    $c = Center $a $edit
    Click-At $a $c[0] $c[1]
    [QaWin]::CtrlKey($a.Handle, 0x53, 0x1F)
    Check 'Ctrl+S dosyayı kaydeder ve Kaydedilmedi kalkar' (Wait-Until { -not (Test-Name $a 'Kaydedilmedi') } 3)
    [QaWin]::Key($a.Handle, 0x1B, 1)
    Check 'Kaydedildikten sonra Esc sormadan anasayfaya döner' (Wait-Until { Test-Name $a '2026/888' } 3)
    # Profil açıkken Yeni dosya düğmesi etkin kalır
    Press $a 'Profil'
    $newBtn = Find-One $a 'Yeni dosya' $CT::Button
    Check 'Profil açıkken Yeni dosya etkin kalır' $newBtn.Current.IsEnabled
    # F1 ile Hakkında açılır ve Esc ile kapanır
    [QaWin]::Key($a.Handle, 0x70, 0x3B)
    Check 'F1 Hakkında ekranını açar' (Wait-Until { Test-Name $a 'Lisans metinlerini aç' } 3)
    [QaWin]::Key($a.Handle, 0x1B, 1)
    Check 'Hakkında ekranı Esc ile kapanır' (Wait-Until { -not (Test-Name $a 'Üçüncü taraf lisansları') } 3)
}
Scenario 'Hatalı alanda sekme değişir, alan işaretlenir, odak ve kaydırma ilk alana gider' {
    $a = Open-App (New-Data 'u2') @{ UZ_START_SCREEN = 'new' }
    Click-Name $a 'Taraflar'
    Check 'Taraflar sekmesi açıldı' (Wait-Until { Test-Name $a 'Dosyadaki rolü' } 3)
    Press $a 'Tarafı ekle'
    Check 'Hatalı kayıtta dosya bilgileri sekmesine dönüldü' (Wait-Until { Test-Name $a 'Adli kurum' } 3)
    Check 'İlk alanın hatası yazılı' (Test-Name $a 'Adli kurum seçin.')
    Check 'Bütün hatalı alanlar işaretli' ((Test-Name $a 'Uzlaştırma numarasını girin.') -and (Test-Name $a 'Suç / suçlar alanını doldurun.') -and (Test-Name $a 'Soruşturma numarasını girin.'))
    # Odak ilk hatalı alandaysa aşağı ok kurumu seçer ve işareti kaldırır.
    [QaWin]::Key($a.Handle, 0x28, 0x50); Start-Sleep -Milliseconds 300
    Check 'İlk hatalı alan odağı aldı' ((Combo $a 0) -eq 'İstanbul') (Combo $a 0)
    Check 'Düzeltilen alanın işareti kalktı' (Wait-Until { -not (Test-Name $a 'Adli kurum seçin.') } 2)
    Check 'Diğer alanlar işaretli kaldı' ((Test-Name $a 'Uzlaştırma numarasını girin.') -and (Test-Name $a 'Suç / suçlar alanını doldurun.'))
    Press $a 'Dosyayı kaydet'
    # Odak sıradaki hatalı alandaysa basılan rakam o alana yazılır.
    [QaWin]::Key($a.Handle, 0x37, 0x08); Start-Sleep -Milliseconds 300
    $e = Find-One $a 'Uzlaştırma numarası' $CT::Edit
    Check 'Sıradaki hatalı alan odağı aldı' ((Get-Text $e) -match '7') (Get-Text $e)
    Set-Text $e '2026/501'
    Check 'Yazılan alanın işareti kalktı' (Wait-Until { -not (Test-Name $a 'Uzlaştırma numarasını girin.') } 2)

    $a = Open-Editor (New-Data 'u2-scroll') 1
    Click-Name $a 'Efe Yıldız · Adli Süreçteki Çocuk'
    Check 'Çocuk formu düzenlemeye açıldı' (Wait-Until { Test-Name $a 'Düzenleniyor: Efe Yıldız' } 3)
    [QaWin]::Wheel($a.Handle, 600, 500, -1600); Start-Sleep -Milliseconds 350
    Set-Text (Find-One $a 'Temsilcinin adı' $CT::Edit) ''
    [QaWin]::Wheel($a.Handle, 600, 500, 2400); Start-Sleep -Milliseconds 350
    Press $a 'Tarafı güncelle'
    Check 'Hatalı temsilci alanı hata verdi' (Wait-Until { Test-Name $a 'Temsilcinin adını girin.' } 3)
    [QaWin]::Key($a.Handle, 0x58, 0x2D); Start-Sleep -Milliseconds 300
    $g = Find-One $a 'Temsilcinin adı' $CT::Edit
    Check 'Hatalı alan odağı aldı' ((Get-Text $g) -match 'x') (Get-Text $g)
    Start-Sleep -Milliseconds 120
    $r = $g.Current.BoundingRectangle
    $o = [QaWin]::Origin($a.Handle); $c = [QaWin]::Client($a.Handle)
    Check 'Hatalı alan görünür alana kaydırıldı' ($r.Top -ge $o[1] -and $r.Bottom -le ($o[1] + $c[1])) "$($r.Top)-$($r.Bottom) / $($o[1])+$($c[1])"
    Set-Text $g 'Veli'
    Check 'Düzeltilince hata yazısı kalktı' (Wait-Until { -not (Test-Name $a 'Temsilcinin adını girin.') } 2)
}

Scenario 'Kapalı dosyada alanlar salt okunur, işlemler pasif ve neden yazılı' {
    $d = New-Data 'kapali'
    $a = Open-App $d
    Pick-Next $a 0 0x28
    Set-Text (Get-Edits $a)[0] '2026/104'
    Start-Sleep -Milliseconds 350
    Press $a '2026/104 — Mala zarar verme'
    $reason = 'Dosya kapalı. Düzenlemek için yeniden açın.'
    Check 'Kapalı dosya açıldı' (Wait-Until { Test-Name $a $reason } 3)
    $edits = Get-Edits $a
    $before = Get-Text $edits[0]
    try { Set-Text $edits[0] '2026/999' } catch {}
    Check 'Kapalı dosyada alan salt okunur' ((Get-Text (Get-Edits $a)[0]) -eq $before) (Get-Text (Get-Edits $a)[0])
    $del = Find-One $a 'Dosyayı sil' $CT::Button
    Check 'Kapalı dosya yeniden açılmadan silinebilir' $del.Current.IsEnabled
    $reopen = Find-One $a 'Dosyayı yeniden aç' $CT::Button
    Check 'Dosyayı yeniden aç etkin' $reopen.Current.IsEnabled
    $db = Join-Path $d 'Veriler\data\uzlastirma.db'
    $hash = Get-Hash $db
    Check 'Kapalı dosyada kaydet düğmesi pasif' (-not (Find-One $a 'Dosyayı kaydet' $CT::Button).Current.IsEnabled)
    [QaWin]::CtrlKey($a.Handle, 0x53, 0x1F)
    Start-Sleep -Milliseconds 250
    Check 'Kapalı dosyada kaydetmek veritabanını değiştirmez' ((Get-Hash $db) -eq $hash)

    Click-Name $a 'Taraflar'
    Check 'Taraflar sekmesi kapalı nedenini gösteriyor' (Wait-Until { Test-Name $a $reason } 2)
    $add = Find-One $a 'Tarafı ekle' $CT::Button
    Check 'Tarafı ekle pasif' (-not $add.Current.IsEnabled)
    $sil = Find-One $a 'Hasan Kapalı — Sil' $CT::Button
    Check 'Sil pasif' (-not $sil.Current.IsEnabled)
    Click-Name $a 'Hasan Kapalı · Şüpheli'
    Check 'Kapalı dosyada taraf satırı açılabiliyor' (Wait-Until { (Get-Text (Get-Edits $a)[0]) -eq 'Hasan' } 3)
    $update = Find-One $a 'Tarafı güncelle' $CT::Button
    Check 'Tarafı güncelle pasif' (-not $update.Current.IsEnabled)
    $new = Find-One $a 'Yeni taraf' $CT::Button
    Check 'Yeni taraf pasif' (-not $new.Current.IsEnabled)
    $name = Find-One $a 'Ad' $CT::Edit
    try { Set-Text $name 'Değişti' } catch {}
    Check 'Kapalı dosyada taraf alanı salt okunur' ((Get-Text $name) -eq 'Hasan')

    Click-Name $a 'Teklif formu'
    Check 'Teklifler sekmesi kapalı nedenini gösteriyor' (Wait-Until { Test-Name $a $reason } 2)
    $offers = Find-One $a 'Teklifleri oluştur' $CT::Button
    Check 'Teklifleri oluştur pasif' (-not $offers.Current.IsEnabled)

    Click-Name $a 'Ek belgeler'
    Check 'Ek belgeler sekmesi kapalı nedenini gösteriyor' (Wait-Until { Test-Name $a $reason } 2)
    $gen = Find-One $a 'Belgeyi oluştur' $CT::Button
    Check 'Belgeyi oluştur pasif' (-not $gen.Current.IsEnabled)

    Click-Name $a 'Uzlaştırma Raporu'
    Check 'Rapor sekmesi kapalı nedenini gösteriyor' (Wait-Until { Test-Name $a $reason } 2)
    $report = Find-One $a 'Raporu oluştur' $CT::Button
    Check 'Raporu oluştur pasif' (-not $report.Current.IsEnabled)
    Check 'Taslağı kaydet düğmesi yok' (-not (Test-Name $a 'Taslağı kaydet'))
    $narr = Find-One $a 'Sürecin anlatımı' $CT::Edit
    $narrBefore = Get-Text $narr
    try { Set-Text $narr 'Değişti' } catch {}
    Check 'Kapalı dosyada rapor metni salt okunur' ((Get-Text (Find-One $a 'Sürecin anlatımı' $CT::Edit)) -eq $narrBefore)

    Click-Name $a 'Dosya bilgileri'
    Check 'Dosya bilgileri sekmesine dönüldü' (Wait-Until { Test-Name $a $reason } 2)
    Press $a 'Dosyayı yeniden aç'
    Check 'Yeniden açınca neden kalktı' (Wait-Until { -not (Test-Name $a $reason) } 3)
    Click-Name $a 'Uzlaştırma Raporu'
    Check 'Yeniden açınca kapat düğmesi geldi' (Wait-Until { @(Find-All $a 'Dosyayı kapat' $CT::Button).Count -ge 1 } 2)
}

Scenario 'Taraf ve belge düğmelerinin adı kişiyi veya belgeyi söyler' {
    $a = Open-Editor (New-Data 'adlar') 1
    $names = @(Get-Names $a '— Sil$' $CT::Button)
    Check 'Her tarafın Sil düğmesi ayrı adlı' ($names.Count -ge 4 -and @($names | Select-Object -Unique).Count -eq $names.Count) ($names -join ' | ')
    Click-Name $a 'Teklif formu'
    $names = @(Get-Names $a "— (Word'ü|PDF'yi) aç$" $CT::Button)
    Check 'Her teklifin Word ve PDF düğmesi ayrı adlı' ($names.Count -ge 4 -and @($names | Select-Object -Unique).Count -eq $names.Count) ($names -join ' | ')
}

function New-Case($a, [string]$Number) {
    Click-Name $a 'Yeni dosya' $CT::Button
    if (-not (Wait-Until { Test-Name $a 'Uzlaştırma numarası' } 4)) { throw 'Yeni dosya açılmadı' }
    Pick-Next $a 0 0x28
    Set-Text (Find-One $a 'Uzlaştırma numarası' $CT::Edit) $Number
    Set-Text (Find-One $a 'C. Başsavcılığı Soruşturma No' $CT::Edit) '2031/55'
    Set-Text (Find-One $a 'Suç / suçlar' $CT::Edit) 'Uydurma suç'
    $start = Find-One $a 'Sürecin başlangıcı' $CT::Edit
    Check 'Sürecin başlangıcı boş geldi' ((Get-Text $start) -eq '') (Get-Text $start)
    Set-Text $start '11.11.2026'
}
function Start-Petition($a) {
    Click-Name $a 'Ek belgeler'
    Set-Text (Find-One $a 'Talep gerekçesi' $CT::Edit) 'Uydurma gerekçe'
    Press $a 'Belgeyi oluştur'
}

Scenario 'Sürecin başlangıcı girilmeden dosya kaydedilmez' {
    $a = Open-App (New-Data 'baslangic')
    New-Case $a '2031/900'
    Set-Text (Find-One $a 'Sürecin başlangıcı' $CT::Edit) ''
    Press $a 'Dosyayı kaydet'
    Check 'Alanda hata yazıyor' (Wait-Until { Get-Names $a 'Tarih girin' } 3)
    Check 'Dosya kaydedilmedi' (-not (Get-Names $a 'Dosya kaydedildi') -and (Test-Name $a 'Kaydedilmedi'))
    Shot $a 'baslangic-bos'
    Set-Text (Find-One $a 'Sürecin başlangıcı' $CT::Edit) '11.11.2026'
    Press $a 'Dosyayı kaydet'
    Check 'Tarih girilince kaydedildi' (Wait-Until { Get-Names $a 'Dosya kaydedildi' } 3)
}

Scenario 'Kaydedilmemiş dosyada üretim önce kaydeder, ikinci kayıt oluşmaz' {
    $a = Open-App (New-Data 'uretim-yeni') @{ UZ_QA_GENERATION_PAUSE_MS = 3000 }
    New-Case $a '2031/901'
    Set-Text (Find-One $a 'Suç / suçlar' $CT::Edit) ''
    Start-Petition $a
    Check 'Eksik bilgiyle üretim başlamadı' (-not (Test-Name $a 'Belge hazırlamayı iptal et'))
    Check 'Eksik alanın bölümü açıldı' (Wait-Until { Test-Name $a 'Suç / suçlar' } 3)
    Set-Text (Find-One $a 'Suç / suçlar' $CT::Edit) 'Uydurma suç'
    Start-Petition $a
    Check 'Üretim başladı' (Wait-Until { Test-Name $a 'Belge hazırlamayı iptal et' } 5)
    Press $a 'Dosyayı kaydet'
    Check 'Üretim sürerken dosya kaydedildi' (Wait-Until { Get-Names $a 'Dosya kaydedildi' } 3)
    Check 'Dilekçe oluşturuldu' (Wait-Until { Get-Names $a 'dilekçesi Word.*oluşturuldu' } 20)
    Shot $a 'uretim-kaydedilmemis'
    if (Test-Name $a 'Kapat') { Press $a 'Kapat' }
    Click-Name $a 'Anasayfa'
    Set-Text (Find-One $a 'Dosyalarda ara' $CT::Edit) '2031/901'
    Check 'Dosya listede bir kez var' (Wait-Until { @(Get-Names $a '^2031/901 — ' $CT::Button).Count -eq 1 -and -not (Test-Name $a '2026/105') } 4) ((Get-Names $a '^2031/901') -join ' | ')
    Shot $a 'uretim-tek-kart'
}

Scenario 'Kayıtlı dosyada üretim sürerken kaydetmek dilekçeyi reddettirmez' {
    $a = Open-App (New-Data 'uretim-kayitli') @{ UZ_QA_GENERATION_PAUSE_MS = 3000 }
    New-Case $a '2031/902'
    Press $a 'Dosyayı kaydet'
    Check 'Dosya kaydedildi' (Wait-Until { Get-Names $a 'Dosya kaydedildi' } 3)
    Start-Petition $a
    Check 'Üretim başladı' (Wait-Until { Test-Name $a 'Belge hazırlamayı iptal et' } 5)
    Press $a 'Dosyayı kaydet'
    Check 'Dilekçe oluşturuldu' (Wait-Until { Get-Names $a 'dilekçesi Word.*oluşturuldu' } 20) ((Get-Names $a 'Dilekçe|değişti') -join ' | ')
    Check 'Ek süre çakışması bildirilmedi' (-not (Get-Names $a 'üretim sırasında değişti'))
    Shot $a 'uretim-kayitli'
}

Scenario 'Boş klasörde ilk açılış profil ekranını gösterir' {
    $d = Join-Path $work 'ilk-acilis'; New-Item -ItemType Directory $d | Out-Null
    foreach ($time in 'İlk', 'İkinci') {
        $a = Open-Window $d -PreservePreferences
        Check "$time açılışta profil ekranı geldi" ((Wait-Until { Test-Name $a 'Profili kaydet' } 4) -and -not (Test-Name $a 'Kayıtlar okunamadı'))
        Shot $a "ilk-acilis-$time"
        Stop-App $a
    }
}

Scenario 'Yarıda kesilen geri yükleme açılışta geri alınır' {
    $d = New-Data 'yarim-geri-yukleme'
    Rename-Item (Join-Path $d 'Veriler') '.Veriler-previous-1'
    New-Item -ItemType Directory (Join-Path $d '.Veriler-restore-1') | Out-Null
    $a = Open-Window $d -PreservePreferences
    Check 'Eski kayıtlar geri geldi' (Wait-Until { Test-Name $a '2026/105' } 4)
    Check 'Eski klasör yerine kondu' ((Test-Path (Join-Path $d 'Veriler\data\uzlastirma.db')) -and -not (Test-Path (Join-Path $d '.Veriler-previous-1')))
    Stop-App $a
    Rename-Item (Join-Path $d 'Veriler') '.Veriler-previous-1'
    New-Item -ItemType Directory (Join-Path $d '.Veriler-previous-2') | Out-Null
    $a = Open-Window $d -PreservePreferences
    Check 'Belirsiz durumda kayıtların yeri yazıldı' (Wait-Until { Get-Names $a '\.Veriler-previous-1' } 4)
    Check 'Belirsiz durumda boş kayıt açılmadı' (-not (Test-Path (Join-Path $d 'Veriler')))
    Shot $a 'yarim-belirsiz'
}

$bytes = [IO.File]::ReadAllBytes($app)
Check 'Program siyah komut penceresi açmaz' ([BitConverter]::ToUInt16($bytes, [BitConverter]::ToInt32($bytes, 0x3C) + 0x5C) -eq 2)
$ver = (Get-Item $app).VersionInfo
$expected = [regex]::Match([IO.File]::ReadAllText((Join-Path $root 'Cargo.toml')), '(?m)^version = "(.+?)"').Groups[1].Value
Check "Dosya sürümü $expected" ($ver.FileVersion -eq $expected -and $ver.ProductVersion -eq $expected) "File=$($ver.FileVersion) Product=$($ver.ProductVersion)"
Check 'Ürün adı ve açıklaması dolu' ($ver.ProductName -eq 'Uzlaştırma' -and -not [string]::IsNullOrWhiteSpace($ver.FileDescription)) "Name=$($ver.ProductName) Desc=$($ver.FileDescription)"
Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
''
"$($script:Count) denetim, $($script:Failed) hata"
exit ([int]($script:Failed -gt 0))
