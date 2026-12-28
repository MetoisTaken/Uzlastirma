#requires -Version 5.1
<#
  qa-klavye.ps1 — Tamamen bos klasorde ilk acilistan baslayarak YALNIZ pencereye
  gonderilen tuslarla (PostMessage WM_KEYDOWN/WM_KEYUP; fare, SetFocus, ValuePattern YOK)
  ve SABIT SEKME SAYISI OLMADAN tam akis denetimi:
    bos klasor ilk acilis -> profil (0 Tab ilk odak) -> yeniden acilis (anasayfa)
    -> DB silinince kurtarma -> yeni dosya -> taraf -> teklif -> rapor
    -> dosyayi kapat / yeniden ac / kapat -> dogrudan Esc (odak kaybi yok) -> yedek.

  Odak tespiti:
    1) UIA HasKeyboardFocus == true (AccessKit arka plan penceresinde calisiyor)
    2) Yedek: UIA odak bos donerse PrintWindow ile FocusRing piksel tespiti.

  Kullanim:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\qa-klavye.ps1 [-Exe <exe>]
#>
param([string]$Exe = '')
. "$PSScriptRoot\qa-pencere-lib.ps1"

Add-Type -ReferencedAssemblies System.Drawing @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;

public static class QaKeys {
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] struct POINT { public int X, Y; }
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] static extern uint MapVirtualKey(uint code, uint mapType);
    [DllImport("user32.dll")] static extern short VkKeyScanW(char ch);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);

    const uint WM_KEYDOWN = 0x0100;
    const uint WM_KEYUP   = 0x0101;

    static IntPtr DownL(int vk, bool ext) { uint sc = MapVirtualKey((uint)vk, 0); uint l = 1u | (sc << 16) | (ext ? 0x01000000u : 0u); return (IntPtr)unchecked((int)l); }
    static IntPtr UpL(int vk, bool ext)   { uint sc = MapVirtualKey((uint)vk, 0); uint l = 0xC0000001u | (sc << 16) | (ext ? 0x01000000u : 0u); return (IntPtr)unchecked((int)l); }

    public static void Key(IntPtr h, int vk) {
        PostMessage(h, WM_KEYDOWN, (IntPtr)vk, DownL(vk, false));
        PostMessage(h, WM_KEYUP,   (IntPtr)vk, UpL(vk, false));
    }
    public static void ExtKey(IntPtr h, int vk) {
        PostMessage(h, WM_KEYDOWN, (IntPtr)vk, DownL(vk, true));
        PostMessage(h, WM_KEYUP,   (IntPtr)vk, UpL(vk, true));
    }
    public static void TypeAscii(IntPtr h, string text) {
        foreach (char ch in text) {
            if (ch == ' ') { Key(h, 0x20); System.Threading.Thread.Sleep(25); continue; }
            if (ch == '/') { ExtKey(h, 0x6F); System.Threading.Thread.Sleep(25); continue; }
            if (ch == '.') { Key(h, 0x6E); System.Threading.Thread.Sleep(25); continue; }
            if (ch == '-') { Key(h, 0x6D); System.Threading.Thread.Sleep(25); continue; }
            short vks = VkKeyScanW(ch);
            if (vks == -1) continue;
            Key(h, vks & 0xFF);
            System.Threading.Thread.Sleep(25);
        }
    }
    public static Bitmap CaptureClient(IntPtr h) {
        RECT r, c; POINT o = new POINT();
        GetWindowRect(h, out r); GetClientRect(h, out c); ClientToScreen(h, ref o);
        var full = new Bitmap(r.R - r.L, r.B - r.T);
        using (var g = Graphics.FromImage(full)) { var dc = g.GetHdc(); PrintWindow(h, dc, 2); g.ReleaseHdc(dc); }
        var client = full.Clone(new Rectangle(o.X - r.L, o.Y - r.T, c.R, c.B), PixelFormat.Format24bppRgb);
        full.Dispose();
        return client;
    }
    public static int RingScore(Bitmap bmp, int x, int y, int w, int h) {
        int topY = y - 3, botY = y + h + 2;
        if (topY < 0 || botY >= bmp.Height || x < 2 || x + w >= bmp.Width) return 0;
        // Odak halkasi 4 kenarda 2px accent-focus cizer; ust kenar scroll tarafindan kesilse bile alt+yan kenarlar gorunur.
        int hits = 0, samples = 0, step = Math.Max(1, w / 20);
        for (int px = x + 6; px < x + w - 6; px += step) {
            samples++;
            Color cTop = bmp.GetPixel(px, topY), cBot = bmp.GetPixel(px, botY);
            Color cBg = bmp.GetPixel(px, Math.Max(0, topY - 4));
            int dTop = Math.Abs(cTop.R - cBg.R) + Math.Abs(cTop.G - cBg.G) + Math.Abs(cTop.B - cBg.B);
            int dBot = Math.Abs(cBot.R - cBg.R) + Math.Abs(cBot.G - cBg.G) + Math.Abs(cBot.B - cBg.B);
            int dSame = Math.Abs(cTop.R - cBot.R) + Math.Abs(cTop.G - cBot.G) + Math.Abs(cTop.B - cBot.B);
            if (dTop > 80 && dBot > 80 && dSame < 25) hits++;
        }
        int score = samples == 0 ? 0 : (hits * 100) / samples;
        if (score >= 60) return score;
        // Ust kenar clip edilmisse (ornegin AppScroll ilk satiri) sol+sag+alt kenarlari denetle
        int lx = x - 3, rx = x + w + 2;
        if (lx < 1 || rx >= bmp.Width - 1) return score;
        int sideHits = 0, sideSamples = 0;
        int yStep = Math.Max(1, h / 8);
        for (int py = y + 4; py < y + h - 4; py += yStep) {
            sideSamples++;
            Color cL = bmp.GetPixel(lx, py), cR = bmp.GetPixel(rx, py);
            Color cOut = bmp.GetPixel(Math.Max(0, lx - 3), py);
            int dL = Math.Abs(cL.R - cOut.R) + Math.Abs(cL.G - cOut.G) + Math.Abs(cL.B - cOut.B);
            int dR = Math.Abs(cR.R - cOut.R) + Math.Abs(cR.G - cOut.G) + Math.Abs(cR.B - cOut.B);
            int dLR = Math.Abs(cL.R - cR.R) + Math.Abs(cL.G - cR.G) + Math.Abs(cL.B - cR.B);
            if (dL > 80 && dR > 80 && dLR < 25) sideHits++;
        }
        return sideSamples == 0 ? score : Math.Max(score, (sideHits * 100) / sideSamples);
    }
}
'@

$root = Split-Path -Parent $PSScriptRoot
if (-not $Exe) { $Exe = Join-Path $root 'target\release\Uzlastirma.exe' }
$Exe = (Resolve-Path -LiteralPath $Exe).Path

$work = Join-Path ([IO.Path]::GetTempPath()) ('uzl-klavye-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force $work | Out-Null
$program = Join-Path $work 'UzlastirmaKlavye.exe'
Copy-Item -LiteralPath $Exe -Destination $program

$script:Pass = 0
$script:Fail = 0
$script:MaxTabs = 0
$script:MaxTabsTarget = ''
$script:UiaFocusHits = 0
$script:RingFallbackHits = 0
$script:FocusCond = New-Object System.Windows.Automation.PropertyCondition $UiaElement::HasKeyboardFocusProperty, $true

function Check([bool]$Ok, [string]$Label) {
    if ($Ok) { $script:Pass++; "  [tamam] $Label" }
    else { $script:Fail++; "  [HATA] $Label" }
}
function Send-Key($App, [int]$Vk, [int]$Pause = 60) {
    [QaKeys]::Key($App.Handle, $Vk)
    Start-Sleep -Milliseconds $Pause
}
function Send-Text($App, [string]$Text, [int]$Pause = 80) {
    [QaKeys]::TypeAscii($App.Handle, $Text)
    Start-Sleep -Milliseconds $Pause
}

# Odaktaki ogeyi UIA HasKeyboardFocus ile okur; arka plan penceresinde UIA bos donerse PrintWindow FocusRing yedegine duser.
function Get-FocusedInfo($App) {
    $el = $App.Root.FindFirst($Scope::Descendants, $script:FocusCond)
    if ($null -ne $el) {
        $script:UiaFocusHits++
        return [pscustomobject]@{ Name = $el.Current.Name; Type = $el.Current.ControlType; Element = $el }
    }
    $bmp = [QaKeys]::CaptureClient($App.Handle)
    try {
        $o = [QaWin]::Origin($App.Handle)
        $best = $null; $bestScore = 60
        foreach ($cand in $App.Root.FindAll($Scope::Descendants, [System.Windows.Automation.Condition]::TrueCondition)) {
            $ct = $cand.Current.ControlType
            if ($ct -notin ($CT::Button, $CT::Edit, $CT::ComboBox, $CT::CheckBox)) { continue }
            if (-not $cand.Current.IsEnabled) { continue }
            $r = $cand.Current.BoundingRectangle
            if ($r.Width -lt 10 -or $r.Height -lt 10) { continue }
            $sc = [QaKeys]::RingScore($bmp, [int]($r.X - $o[0]), [int]($r.Y - $o[1]), [int]$r.Width, [int]$r.Height)
            if ($sc -gt $bestScore) {
                $bestScore = $sc
                $best = [pscustomobject]@{ Name = $cand.Current.Name; Type = $ct; Element = $cand }
            }
        }
        if ($null -ne $best) { $script:RingFallbackHits++ }
        return $best
    } finally { $bmp.Dispose() }
}

# Sabit sekme sayisi kullanmadan hedef denetime varana kadar Tab gonderir.
function Tab-To($App, [string]$Name, $Type = $null, [int]$MaxSteps = 80) {
    for ($step = 0; $step -le $MaxSteps; $step++) {
        $f = Get-FocusedInfo $App
        if ($null -ne $f -and $f.Name -eq $Name -and ($null -eq $Type -or $f.Type -eq $Type)) {
            if ($step -gt $script:MaxTabs) {
                $script:MaxTabs = $step
                $script:MaxTabsTarget = $Name
            }
            return $step
        }
        Send-Key $App 0x09 45
    }
    return -1
}

function Type-Into($App, [string]$FieldName, [string]$Value) {
    $steps = Tab-To $App $FieldName $CT::Edit
    if ($steps -lt 0) { return -1 }
    $el = Find-One $App $FieldName $CT::Edit
    $cur = Get-Text $el
    if ($cur.Length -gt 0) {
        Send-Key $App 0x23 30 # End
        for ($k = 0; $k -lt ($cur.Length + 2); $k++) { Send-Key $App 0x08 20 }
    }
    Send-Text $App $Value 100
    return $steps
}

function Pick-Combo($App, [string]$ComboName, [int]$DownSteps = 1) {
    $steps = Tab-To $App $ComboName $CT::ComboBox
    if ($steps -lt 0) { return -1 }
    Send-Key $App 0x24 50 # Home
    for ($k = 0; $k -lt $DownSteps; $k++) { Send-Key $App 0x28 50 }
    return $steps
}

function Press-Button($App, [string]$ButtonName, [int]$AfterMs = 300) {
    $steps = Tab-To $App $ButtonName $CT::Button
    if ($steps -lt 0) { return -1 }
    Send-Key $App 0x0D $AfterMs
    return $steps
}

$app = $null
try {
    '=== 1. TAMAMEN BOS KLASORDE ILK ACILIS VE ILK ODAK ==='
    $data = Join-Path $work 'tam-bos'
    New-Item -ItemType Directory -Force $data | Out-Null
    $app = Start-App $program $data @{} 'light' '1366,900' -PreservePreferences
    Start-Sleep -Milliseconds 250

    $profVisible = Test-Name $app 'Profili kaydet'
    $recovVisible = Test-Name $app 'Kayıtlar okunamadı'
    Check ($profVisible -and -not $recovVisible) 'Tamamen bos klasorde ilk acilista Profil acildi (Kayitlar okunamadi acilmadi)'
    if (-not $profVisible) { throw 'Ilk acilista Profil ekrani gelmedi' }

    # Ilk kurulumda odak 0 Tab ile dogrudan "Ad ve soyad" alaninda olmali
    # (Not: Turkce Q klavyede ASCII 'i' tusu 'ı' yazar; bu nedenle 'klavye deneme' kullanilir)
    Send-Text $app 'klavye deneme' 120
    $firstVal = Get-Text (Find-One $app 'Ad ve soyad' $CT::Edit)
    Check ($firstVal -eq 'klavye deneme') "Ilk kurulumda 0 Tab ile dogrudan Ad ve soyad yazildi ('$firstVal')"

    $sTc = Type-Into $app 'T.C. kimlik numarası' '10000000146'
    $sReg = Type-Into $app 'Uzlaştırmacı sicil numarası' '55443'
    $sPh = Type-Into $app 'Telefon' '05321112233'
    $sIb = Type-Into $app 'IBAN' '330006100519786457841326'
    $sAd = Type-Into $app 'Adres' 'deneme sokak no 1'
    Check ($sTc -ge 0 -and $sReg -ge 0 -and $sPh -ge 0 -and $sIb -ge 0 -and $sAd -ge 0) "Profil alanlari dinamik Tab ile dolduruldu (TC=$sTc, Sicil=$sReg, Tel=$sPh, IBAN=$sIb, Adres=$sAd)"

    $sSaveProf = Press-Button $app 'Profili kaydet' 450
    Check ($sSaveProf -ge 0 -and (Test-Name $app 'Dosyalarda ara')) "Profili kaydet ($sSaveProf Tab) -> Anasayfa acildi"
    if (-not (Test-Name $app 'Dosyalarda ara')) { throw 'Profil kaydedilemedi' }
    Stop-App $app; $app = $null

    # Yeniden acilista anasayfa gelmeli (profil korunmus)
    $app = Start-App $program $data @{} 'light' '1366,900' -PreservePreferences
    Start-Sleep -Milliseconds 250
    Check (Test-Name $app 'Dosyalarda ara') 'Program kapanip yeniden acilinca dogrudan Anasayfa geldi'
    Stop-App $app; $app = $null

    # Veritabani silinip yeniden acilinca kurtarma ekrani gelmeli (bos klasor korumasi bozulmamis)
    $deletedDbCopy = Join-Path $work 'db-silindi'
    Copy-Item -LiteralPath $data -Destination $deletedDbCopy -Recurse
    Remove-Item -LiteralPath (Join-Path $deletedDbCopy 'Veriler\data\uzlastirma.db') -Force
    $appDel = Start-App $program $deletedDbCopy @{} 'light' '1366,900' -PreservePreferences
    try {
        Start-Sleep -Milliseconds 250
        Check ((Test-Name $appDel 'Kayıtlar okunamadı') -and -not (Test-Name $appDel 'Profili kaydet')) 'Veritabani silinip acilinca Kayitlar okunamadi ekrani geldi (koruma saglam)'
    } finally { Stop-App $appDel }

    # Akisa ayni bos klasorden olusan canli veriyle devam et
    [IO.File]::WriteAllText((Join-Path $data 'Veriler\backups\last-auto-backup.txt'), [DateTimeOffset]::UtcNow.ToString('o'))
    $app = Start-App $program $data @{} 'light' '1366,900'

    '=== 2. ANASAYFA -> YENI DOSYA (DINAMIK TAB) ==='
    $sNew = Press-Button $app 'Yeni dosya' 300
    Check ($sNew -ge 0 -and (Test-Name $app 'Dosyayı kaydet')) "Yeni dosya acildi ($sNew Tab)"

    $sAg = Pick-Combo $app 'Adli kurum' 1
    $sCn = Type-Into $app 'Uzlaştırma numarası' '2026/777'
    $sPn = Type-Into $app 'C. Başsavcılığı Soruşturma No' '2026/8888'
    $sOf = Type-Into $app 'Suç / suçlar' 'klavye deneme sucu'
    $sSt = Type-Into $app 'Sürecin başlangıcı' '01122026'
    $null = Press-Button $app 'Uzlaştırma Raporu' 300
    $sRs = Pick-Combo $app 'Uzlaştırma sonucu' 1
    $sRd = Type-Into $app 'Rapor tarihi' '20122026'
    $sRp = Type-Into $app 'Rapor yeri' 'istanbul'
    Check ($sAg -ge 0 -and $sCn -ge 0 -and $sPn -ge 0 -and $sOf -ge 0 -and $sRs -ge 0 -and $sSt -ge 0 -and $sRd -ge 0 -and $sRp -ge 0) 'Dosya alanlari dinamik Tab ile dolduruldu'

    $sSaveCase = Press-Button $app 'Dosyayı kaydet' 400
    Check ($sSaveCase -ge 0 -and (Test-Name $app 'Açık')) "Dosyayi kaydet ($sSaveCase Tab) -> Acik rozeti gorundu"

    '=== 3. TARAFLAR SEKMESI VE KAYBOLAN DUGME ODAK TESTI ==='
    $sTab2 = Press-Button $app 'Taraflar' 300
    Check ($sTab2 -ge 0 -and (Test-Name $app 'Dosyadaki rolü')) "Taraflar sekmesine gecildi ($sTab2 Tab)"

    $sRole = Pick-Combo $app 'Dosyadaki rolü' 1
    $sPF = Type-Into $app 'Ad' 'mehmet'
    $sPL = Type-Into $app 'Soyad' 'klavye'
    $sPT = Type-Into $app 'T.C. kimlik numarası' '10000000008'
    $sPP = Type-Into $app 'Telefon' '05331112233'
    $sPB = Type-Into $app 'Doğum tarihi' '01021990'
    $sAdd = Press-Button $app 'Tarafı ekle' 400
    Check ($sRole -ge 0 -and $sPF -ge 0 -and $sPL -ge 0 -and $sPT -ge 0 -and $sPP -ge 0 -and $sPB -ge 0 -and $sAdd -ge 0 -and (Test-Name $app 'mehmet klavye · Şüpheli')) "Taraf eklendi ($sAdd Tab)"

    # Kaybolan dugme kontrolu: Taraf duzenle -> Duzenlemeden vazgec (dugme kalkar, odak kaybolmamali)
    $sRow = Press-Button $app 'mehmet klavye · Şüpheli' 300
    $editOpened = Test-Name $app 'Düzenlemeden vazgeç'
    $sCancelEdit = if ($editOpened) { Press-Button $app 'Düzenlemeden vazgeç' 300 } else { -1 }
    $editClosed = -not (Test-Name $app 'Düzenlemeden vazgeç')
    $afterCancel = Get-FocusedInfo $app
    Check ($null -ne $afterCancel -and $afterCancel.Name -eq 'Ad') 'Duzenlemeden vazgecince imlec Ad alaninda'
    $sTab3 = Press-Button $app 'Teklif formu' 300
    Check ($sRow -ge 0 -and $editOpened -and $sCancelEdit -ge 0 -and $editClosed -and $sTab3 -ge 0 -and (Test-Name $app 'Teklifleri oluştur')) "Taraf duzenle ($sRow Tab) -> Duzenlemeden vazgec ($sCancelEdit Tab) sonrasi odak korunup Teklif formu ($sTab3 Tab) acildi"

    '=== 4. TEKLIF FORMU ==='
    $sGenO = Press-Button $app 'Teklifleri oluştur' 150
    $null = Find-One $app 'Kapat' $CT::Button 0 25000
    Send-Key $app 0x1B 300
    $offerPdfs = @(Get-ChildItem -Recurse -Path (Join-Path $data 'Dosyalar') -Filter '*Teklif*.pdf')
    Check ($sGenO -ge 0 -and -not (Test-Name $app 'Klasörü aç') -and $offerPdfs.Count -ge 1) "Teklif uretildi ($sGenO Tab), Esc ile kapandi ($($offerPdfs.Count) PDF)"

    '=== 5. RAPOR ==='
    $sTab5 = Press-Button $app 'Uzlaştırma Raporu' 300
    $sNar = Type-Into $app 'Sürecin anlatımı' 'yalniz klavye ile yazilan rapor anlatimi.'
    $sGenR = Press-Button $app 'Raporu oluştur' 150
    $null = Find-One $app 'Kapat' $CT::Button 0 25000
    Send-Key $app 0x1B 300
    $repPdfs = @(Get-ChildItem -Recurse -Path (Join-Path $data 'Dosyalar') -Filter '*Rapor*.pdf')
    Check ($sTab5 -ge 0 -and $sNar -ge 0 -and $sGenR -ge 0 -and -not (Test-Name $app 'Klasörü aç') -and $repPdfs.Count -ge 1) "Rapor uretildi ($sGenR Tab), Esc ile kapandi ($($repPdfs.Count) PDF)"

    '=== 6. DOSYAYI KAPAT / YENIDEN AC / KAPAT VE DOGRUDAN ESC ==='
    $sTab1 = Press-Button $app 'Uzlaştırma Raporu' 300
    $sClose1 = Press-Button $app 'Dosyayı kapat' 400
    Check ($sTab1 -ge 0 -and $sClose1 -ge 0 -and (Test-Name $app 'Kapalı')) "Dosyayi kapat ($sClose1 Tab) -> Kapali"

    $sReopen = Press-Button $app 'Dosyayı yeniden aç' 400
    Check ($sReopen -ge 0 -and (Test-Name $app 'Açık')) "Dosyayi yeniden ac ($sReopen Tab) -> Acik"

    $sClose2 = Press-Button $app 'Dosyayı kapat' 400
    Check ($sClose2 -ge 0 -and (Test-Name $app 'Kapalı')) "Dosya tekrar kapatildi ($sClose2 Tab)"

    # Kapatilan dugme yok olduktan hemen sonra HIC Tab basmadan dogrudan Esc calismali!
    Send-Key $app 0x1B 350
    Check (Test-Name $app 'Dosyalarda ara') 'Dosyayi kapat sonrasi odak kaybolmadi: dogrudan Esc ile Anasayfaya donuldu'

    '=== 7. YEDEKLEME ==='
    $sBNav = Press-Button $app 'Yedekleme' 300
    $sBMake = Press-Button $app 'Yedek oluştur' 600
    $zips = @(Get-ChildItem -Path (Join-Path $data 'Veriler\backups') -Filter 'uzlastirma-manual-*.zip')
    Check ($sBNav -ge 0 -and $sBMake -ge 0 -and $zips.Count -ge 1) "Yedekleme ($sBNav Tab) -> Yedek olustur ($sBMake Tab, $($zips.Count) ZIP)"

    Stop-App $app; $app = $null
} finally {
    if ($app) { Stop-App $app }
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}

"En yuksek tek adim Tab sayisi: $script:MaxTabs (hedef: '$script:MaxTabsTarget')"
"Odak okuma yontemi: UIA HasKeyboardFocus=$script:UiaFocusHits, PrintWindow FocusRing yedek=$script:RingFallbackHits"
"Klavye akis denetimi: $script:Pass gecti, $script:Fail kaldi."
exit ([int]($script:Fail -gt 0))
