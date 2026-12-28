#requires -Version 5.1
<#
  qa-belgeler-dugme.ps1 — Gercek pencerede dugmeye basilarak belge uretimi (T-2).
  Muhtira, SEGBIS, Istinabe, Tebligat, 1. ve 2. ek sure, teklif (1, 2, 4, 8, 14 taraf)
  ve rapor gercek pencerede dugmeye basilarak uretilir; DOCX ve PDF'nin olustugu,
  acilabildigi ve metninin girilen bilgiyi icerdigi denetlenir.

  Kullanim:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\qa-belgeler-dugme.ps1 [-Exe <exe>] [-Only ek,teklif,rapor]
#>
param(
    [string]$Exe = '',
    [string[]]$Only = @('ek', 'teklif', 'rapor')
)
. "$PSScriptRoot\qa-pencere-lib.ps1"
Add-Type -AssemblyName System.IO.Compression.FileSystem

$selected = @{}
foreach ($item in $Only) {
    foreach ($part in ($item -split ',')) {
        $p = $part.Trim().ToLowerInvariant()
        if ($p) { $selected[$p] = $true }
    }
}
function Want([string]$Name) { $selected.ContainsKey($Name) }

$root = Split-Path -Parent $PSScriptRoot
if (-not $Exe) { $Exe = Join-Path $root 'target\release\Uzlastirma.exe' }
$Exe = (Resolve-Path -LiteralPath $Exe).Path
$sqlite = (Get-Command sqlite3 -ErrorAction Stop).Source
$pdftotext = (Get-Command pdftotext -ErrorAction Stop).Source

$work = Join-Path ([IO.Path]::GetTempPath()) ('uzl-belge-dugme-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force $work | Out-Null
$program = Join-Path $work 'UzlastirmaBelge.exe'
Copy-Item -LiteralPath $Exe -Destination $program

$script:Pass = 0
$script:Fail = 0
function Check([bool]$Ok, [string]$Label) {
    if ($Ok) { $script:Pass++; "  [tamam] $Label" }
    else { $script:Fail++; "  [HATA] $Label" }
}

function Read-DocxText([string]$Path) {
    $zip = [IO.Compression.ZipFile]::OpenRead($Path)
    try {
        $sb = New-Object Text.StringBuilder
        foreach ($entry in $zip.Entries) {
            if ($entry.FullName -match '^word/(document|header\d+|footer\d+)\.xml$') {
                $sr = New-Object IO.StreamReader($entry.Open(), [Text.Encoding]::UTF8)
                try { $xmlText = $sr.ReadToEnd() } finally { $sr.Dispose() }
                [xml]$doc = $xmlText
                $nodes = $doc.SelectNodes('//*[local-name()="t"]')
                foreach ($n in $nodes) { [void]$sb.Append($n.InnerText); [void]$sb.Append(' ') }
            }
        }
        return $sb.ToString()
    } finally {
        $zip.Dispose()
    }
}

function Read-PdfText([string]$Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    if ($bytes.Length -lt 5 -or [Text.Encoding]::ASCII.GetString($bytes, 0, 5) -ne '%PDF-') {
        throw "Gecersiz PDF imzasi: $Path"
    }
    $outTxt = Join-Path $work ([guid]::NewGuid().ToString('N') + '.txt')
    try {
        & $pdftotext -enc UTF-8 $Path $outTxt
        if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $outTxt)) {
            throw "pdftotext PDF okuyamadi: $Path"
        }
        return [IO.File]::ReadAllText($outTxt, [Text.Encoding]::UTF8)
    } finally {
        Remove-Item -Force $outTxt -ErrorAction SilentlyContinue
    }
}

function Verify-Pair([string]$Label, [string]$DocxPath, [string[]]$MustContain) {
    $pdfPath = [IO.Path]::ChangeExtension($DocxPath, '.pdf')
    $docxOk = Test-Path -LiteralPath $DocxPath -PathType Leaf
    $pdfOk = Test-Path -LiteralPath $pdfPath -PathType Leaf
    Check ($docxOk -and $pdfOk) "${Label}: DOCX ve PDF olustu ($([IO.Path]::GetFileName($DocxPath)))"
    if (-not ($docxOk -and $pdfOk)) { return }
    try {
        $docxText = Read-DocxText $DocxPath
        $pdfText = Read-PdfText $pdfPath
        $normDocx = ($docxText -replace '\s+', ' ')
        $normPdf = ($pdfText -replace '\s+', ' ')
        $missingDocx = @()
        $missingPdf = @()
        foreach ($needle in $MustContain) {
            if ($normDocx.IndexOf($needle, [StringComparison]::OrdinalIgnoreCase) -lt 0) { $missingDocx += $needle }
            if ($normPdf.IndexOf($needle, [StringComparison]::OrdinalIgnoreCase) -lt 0) { $missingPdf += $needle }
        }
        Check ($missingDocx.Count -eq 0) "${Label}: DOCX acildi ve beklenen metni iceriyor$(if ($missingDocx.Count) { ' (eksik: ' + ($missingDocx -join ', ') + ')' })"
        Check ($missingPdf.Count -eq 0) "${Label}: PDF acildi ve beklenen metni iceriyor$(if ($missingPdf.Count) { ' (eksik: ' + ($missingPdf -join ', ') + ')' })"
    } catch {
        Check $false "${Label}: belge okuma hatasi ($($_.Exception.Message))"
    }
}

function Select-Combo-Index($App, [string]$ComboName, [int]$TargetIndex) {
    $combo = Find-One $App $ComboName $CT::ComboBox
    $expand = $combo.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern)
    $expand.Expand()
    Start-Sleep -Milliseconds 120
    [QaWin]::Key($App.Handle, 0x24, 0x47); Start-Sleep -Milliseconds 40 # Home
    for ($i = 0; $i -lt $TargetIndex; $i++) {
        [QaWin]::Key($App.Handle, 0x28, 0x50); Start-Sleep -Milliseconds 30 # Down
    }
    [QaWin]::Key($App.Handle, 0x0D, 0x1C); Start-Sleep -Milliseconds 180 # Enter
}

function Wait-And-Close-Result($App, [int]$TimeoutMs = 30000) {
    $btn = Find-One $App 'Kapat' $CT::Button 0 $TimeoutMs
    $c = Center $App $btn
    Click-At $App $c[0] $c[1] 200
}

function Seed-Database([string]$DataDir, [int[]]$OfferPartyCounts) {
    $veriler = Join-Path $DataDir 'Veriler'
    $dbDir = Join-Path $veriler 'data'
    $dosyalar = Join-Path $DataDir 'Dosyalar'
    $backups = Join-Path $veriler 'backups'
    New-Item -ItemType Directory -Force $dbDir, $dosyalar, $backups | Out-Null
    [IO.File]::WriteAllText((Join-Path $backups 'last-auto-backup.txt'), [DateTimeOffset]::UtcNow.ToString('o'))

    $dbPath = Join-Path $dbDir 'uzlastirma.db'
    $ts = '2026-12-01T10:00:00+03:00'
    $profId = [guid]::NewGuid().ToString()
    $sql = New-Object Text.StringBuilder
    [void]$sql.AppendLine(@"
PRAGMA foreign_keys = ON;
CREATE TABLE SchemaVersions (Version INTEGER NOT NULL PRIMARY KEY);
CREATE TABLE MediatorProfiles (Id TEXT NOT NULL PRIMARY KEY, TcKimlikNo TEXT NOT NULL, FullName TEXT NOT NULL, RegistryNo TEXT NOT NULL, Phone TEXT NOT NULL, Email TEXT NOT NULL, BankName TEXT NOT NULL, Iban TEXT NOT NULL, Address TEXT NOT NULL, CreatedAt TEXT NOT NULL, UpdatedAt TEXT NOT NULL);
CREATE TABLE CaseFiles (Id TEXT NOT NULL PRIMARY KEY, AgencyName TEXT NOT NULL, ConciliationNo TEXT NOT NULL, ProcessType INTEGER NOT NULL, InvestigationNo TEXT NOT NULL, ProsecutionNo TEXT NOT NULL, OffenseSummary TEXT NOT NULL, AssignmentDate TEXT NULL, DocumentsReceivedDate TEXT NULL, ProcessStartDate TEXT NULL, Extension1Enabled INTEGER NOT NULL, Extension1Date TEXT NULL, Extension1Days INTEGER NOT NULL, Extension2Enabled INTEGER NOT NULL, Extension2Date TEXT NULL, Extension2Days INTEGER NOT NULL, Expenses TEXT NOT NULL, TurkeyServiceAddress TEXT NOT NULL, Result TEXT NOT NULL, ReportDate TEXT NULL, ReportPlace TEXT NOT NULL, Status INTEGER NOT NULL, CreatedAt TEXT NOT NULL, UpdatedAt TEXT NOT NULL, ClosedAt TEXT NULL, Extension1Reason TEXT NOT NULL DEFAULT '', Extension2Reason TEXT NOT NULL DEFAULT '');
CREATE TABLE Parties (Id TEXT NOT NULL PRIMARY KEY, CaseId TEXT NOT NULL, FirstName TEXT NOT NULL, LastName TEXT NOT NULL, TcKimlikNo TEXT NOT NULL, FatherName TEXT NOT NULL, MotherName TEXT NOT NULL, BirthPlace TEXT NOT NULL, BirthDate TEXT NULL, Phone TEXT NOT NULL, TurkeyAddress TEXT NOT NULL, RoleCode INTEGER NOT NULL, RoleDisplayName TEXT NOT NULL, OfferRequired INTEGER NOT NULL, IsLegalRepresentative INTEGER NOT NULL, LegalRepresentativeId TEXT NULL, RepresentedPartyId TEXT NULL, CreatedAt TEXT NOT NULL, UpdatedAt TEXT NOT NULL, AttorneyClientId TEXT NULL, BarAssociation TEXT NOT NULL DEFAULT '', BarRegistrationNo TEXT NOT NULL DEFAULT '', FOREIGN KEY (CaseId) REFERENCES CaseFiles(Id) ON DELETE CASCADE);
CREATE TABLE Offers (Id TEXT NOT NULL PRIMARY KEY, CaseId TEXT NOT NULL, RecipientPartyId TEXT NOT NULL, OfferDate TEXT NULL, ResponseDate TEXT NULL, Status INTEGER NOT NULL, SelectedRoleCode INTEGER NOT NULL, DocxPath TEXT NULL, PdfPath TEXT NULL, CreatedAt TEXT NOT NULL, UpdatedAt TEXT NOT NULL, FOREIGN KEY (CaseId) REFERENCES CaseFiles(Id) ON DELETE CASCADE, FOREIGN KEY (RecipientPartyId) REFERENCES Parties(Id) ON DELETE CASCADE);
CREATE TABLE Reports (Id TEXT NOT NULL PRIMARY KEY, CaseId TEXT NOT NULL, Type INTEGER NOT NULL, Narrative TEXT NOT NULL, Result TEXT NOT NULL, ReportDate TEXT NULL, ReportPlace TEXT NOT NULL, DocxPath TEXT NULL, PdfPath TEXT NULL, FOREIGN KEY (CaseId) REFERENCES CaseFiles(Id) ON DELETE CASCADE);
CREATE TABLE PerformanceItems (Id TEXT NOT NULL PRIMARY KEY, ReportId TEXT NOT NULL, Description TEXT NOT NULL, PerformanceType TEXT NOT NULL, AmountOrValue TEXT NOT NULL, Recipient TEXT NOT NULL, DueDate TEXT NULL, DueTime TEXT NULL, InstallmentInfo TEXT NOT NULL, Completed INTEGER NOT NULL, SortOrder INTEGER NOT NULL, FOREIGN KEY (ReportId) REFERENCES Reports(Id) ON DELETE CASCADE);
CREATE TABLE GeneratedDocuments (Id TEXT NOT NULL PRIMARY KEY, CaseId TEXT NOT NULL, RecipientPartyId TEXT NULL, Kind TEXT NOT NULL, DocxPath TEXT NOT NULL, PdfPath TEXT NULL, DocxSha256 TEXT NOT NULL, PdfSha256 TEXT NULL, CreatedAt TEXT NOT NULL, FOREIGN KEY (CaseId) REFERENCES CaseFiles(Id) ON DELETE CASCADE, FOREIGN KEY (RecipientPartyId) REFERENCES Parties(Id) ON DELETE SET NULL);
INSERT INTO SchemaVersions VALUES (1),(2),(3),(4);
INSERT INTO MediatorProfiles VALUES ('$profId','10000000146','Deneme Uzlaştırmacı','34567','05321112233','deneme@ornek.invalid','Örnek Banka','TR330006100519786457841326','Deneme Cad. No:1 İstanbul','$ts','$ts');
"@)

    foreach ($n in $OfferPartyCounts) {
        $caseId = [guid]::NewGuid().ToString()
        $concNo = "2026/$(500 + $n)"
        $invNo = "2026/$(9000 + $n)"
        $offense = "Belge testi $n tarafli"
        [void]$sql.AppendLine("INSERT INTO CaseFiles VALUES ('$caseId','Küçükçekmece','$concNo',0,'$invNo','','$offense','2026-12-01','2026-12-02','2026-12-03',0,NULL,0,0,NULL,0,'','','UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.','2026-12-20','Silivri',0,'$ts','$ts',NULL,'','');")
        for ($i = 1; $i -le $n; $i++) {
            $partyId = [guid]::NewGuid().ToString()
            $roleCode = if ($i % 2 -eq 1) { 1 } else { 9 }
            $roleName = if ($roleCode -eq 1) { 'Şüpheli' } else { 'Müşteki' }
            $tc = "10000000{0:D3}" -f ($i * 7)
            $first = "Taraf$i"
            $last = "Ornek$n"
            [void]$sql.AppendLine("INSERT INTO Parties VALUES ('$partyId','$caseId','$first','$last','$tc','Baba$i','Anne$i','İstanbul','1990-01-01','05320000000','Örnek Mah. $i. Sokak No:$i İstanbul',$roleCode,'$roleName',1,0,NULL,NULL,'$ts','$ts',NULL,'','');")
        }
    }
    $sqlFile = Join-Path $work ('seed-' + [guid]::NewGuid().ToString('N') + '.sql')
    [IO.File]::WriteAllText($sqlFile, $sql.ToString(), [Text.UTF8Encoding]::new($false))
    & $sqlite $dbPath ".read $($sqlFile -replace '\\','/')"
    if ($LASTEXITCODE -ne 0) { throw "SQLite seed hatasi ($LASTEXITCODE)" }
}

$app = $null
try {
    if (Want 'ek' -or Want 'rapor') {
        '=== EK BELGELER (1./2. EK SURE, MUHTIRA, SEGBIS, ISTINABE, TEBLIGAT) VE RAPOR ==='
        $data = Join-Path $work 'veri-ek'
        Seed-Database $data @(2)
        $app = Start-App $program $data @{} 'light' '1366,900'
        Click-Name $app '2026/502 — Belge testi 2 tarafli' $CT::Button 0 250
        $null = Find-One $app 'Dosyayı kaydet'

        if (Want 'ek') {
            Click-Name $app 'Ek belgeler' $CT::Button 0 250
            $docsRoot = Join-Path $data 'Dosyalar'

            # 1. ek sure
            Set-Text (Find-One $app 'Ek süre (gün)' $CT::Edit) '15'
            Set-Text (Find-One $app 'Talep gerekçesi' $CT::Edit) 'Birinci ek sure ozel gerekcesi 901'
            Click-Name $app 'Belgeyi oluştur' $CT::Button 0 100
            Wait-And-Close-Result $app
            $f1 = @(Get-ChildItem -Recurse -Path $docsRoot -Filter '*1*.docx' | Where-Object { $_.FullName -like '*Ek Süre*' }) | Select-Object -First 1
            if (-not $f1) { $f1 = @(Get-ChildItem -Recurse -Path $docsRoot -Filter '*.docx' | Sort-Object LastWriteTime -Descending) | Select-Object -First 1 }
            Verify-Pair '1. Ek Sure' $f1.FullName @('2026/502', '15', 'Birinci ek sure ozel gerekcesi 901')

            # 2. ek sure
            Select-Combo-Index $app 'Talep türü' 1
            Set-Text (Find-One $app 'Ek süre (gün)' $CT::Edit) '10'
            Set-Text (Find-One $app 'Talep gerekçesi' $CT::Edit) 'Ikinci ek sure ozel gerekcesi 902'
            Click-Name $app 'Belgeyi oluştur' $CT::Button 0 100
            Wait-And-Close-Result $app
            $f2 = @(Get-ChildItem -Recurse -Path $docsRoot -Filter '*2*.docx' | Where-Object { $_.FullName -like '*Ek Süre*' }) | Select-Object -First 1
            if (-not $f2) { $f2 = @(Get-ChildItem -Recurse -Path $docsRoot -Filter '*.docx' | Sort-Object LastWriteTime -Descending) | Select-Object -First 1 }
            Verify-Pair '2. Ek Sure' $f2.FullName @('2026/502', '10', 'Ikinci ek sure ozel gerekcesi 902')

            # Muhtira (index 1)
            Select-Combo-Index $app 'Belge türü' 1
            Select-Combo-Index $app 'Taraf' 1
            Click-Name $app 'Belgeyi oluştur' $CT::Button 0 100
            Wait-And-Close-Result $app
            $fM = @(Get-ChildItem -Recurse -Path $docsRoot -Filter '*Muht*.docx' | Sort-Object LastWriteTime -Descending) | Select-Object -First 1
            Verify-Pair 'Muhtira' $fM.FullName @('2026/502', 'Taraf1')

            # SEGBIS (index 2)
            Select-Combo-Index $app 'Belge türü' 2
            Select-Combo-Index $app 'Taraf' 1
            Set-Text (Find-One $app 'Bulunduğu ceza infaz kurumu' $CT::Edit) 'Silivri Acik Ceza Infaz Kurumu'
            Click-Name $app 'Belgeyi oluştur' $CT::Button 0 100
            Wait-And-Close-Result $app
            $fS = @(Get-ChildItem -Recurse -Path $docsRoot -Filter '*SEGB*.docx' | Sort-Object LastWriteTime -Descending) | Select-Object -First 1
            Verify-Pair 'SEGBIS' $fS.FullName @('2026/502', 'Taraf1', 'Silivri Acik Ceza Infaz Kurumu')

            # Istinabe (index 3)
            Select-Combo-Index $app 'Belge türü' 3
            Select-Combo-Index $app 'Taraf' 2
            Set-Text (Find-One $app 'Talimatın gönderileceği başsavcılık' $CT::Edit) 'İzmir'
            Click-Name $app 'Belgeyi oluştur' $CT::Button 0 100
            Wait-And-Close-Result $app
            $fI = @(Get-ChildItem -Recurse -Path $docsRoot -Filter '*İstinabe*.docx' | Sort-Object LastWriteTime -Descending) | Select-Object -First 1
            if (-not $fI) { $fI = @(Get-ChildItem -Recurse -Path $docsRoot -Filter '*Istinabe*.docx' | Sort-Object LastWriteTime -Descending) | Select-Object -First 1 }
            Verify-Pair 'Istinabe' $fI.FullName @('2026/502', 'Taraf2', 'İzmir')

            # Tebligat (index 4)
            Select-Combo-Index $app 'Belge türü' 4
            $checks = @($app.Root.FindAll($Scope::Descendants, (New-Object System.Windows.Automation.PropertyCondition $UiaElement::ControlTypeProperty, $CT::CheckBox)))
            foreach ($cb in $checks) {
                $tp = $cb.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern)
                if ($tp.Current.ToggleState -ne [System.Windows.Automation.ToggleState]::On) {
                    $tp.Toggle(); Start-Sleep -Milliseconds 80
                }
            }
            Click-Name $app 'Belgeyi oluştur' $CT::Button 0 100
            Wait-And-Close-Result $app
            $fT = @(Get-ChildItem -Recurse -Path $docsRoot -Filter '*Tebligat*.docx' | Sort-Object LastWriteTime -Descending) | Select-Object -First 1
            Verify-Pair 'Tebligat' $fT.FullName @('2026/502', 'Taraf1', 'Taraf2')
        }

        if (Want 'rapor') {
            Click-Name $app 'Uzlaştırma Raporu' $CT::Button 0 250
            Set-Text (Find-One $app 'Sürecin anlatımı' $CT::Edit) 'Gercek pencere dugmesinden girilen ozgun anlatim 7742.'
            Click-Name $app 'Raporu oluştur' $CT::Button 0 100
            Wait-And-Close-Result $app
            $fR = @(Get-ChildItem -Recurse -Path (Join-Path $data 'Dosyalar') -Filter '*Rapor*.docx' | Sort-Object LastWriteTime -Descending) | Select-Object -First 1
            Verify-Pair 'Rapor' $fR.FullName @('2026/502', 'Taraf1', 'Taraf2', 'ozgun anlatim 7742', 'Silivri')
            $docxNorm = ((Read-DocxText $fR.FullName) -replace '\s+', ' ')
            Check 'Rapor yeri kurumdan ayri yazildi' ($docxNorm.Contains('Raporun düzenlendiği yer ve tarihi: Silivri') -and -not $docxNorm.Contains('Küçükçekmece Cumhuriyet Başsavcılığı'))
        }

        Stop-App $app
        $app = $null
    }

    if (Want 'teklif') {
        '=== TEKLIF FORMLARI (1, 2, 4, 8, 14 TARAF) ==='
        $counts = @(1, 2, 4, 8, 14)
        $data = Join-Path $work 'veri-teklif'
        Seed-Database $data $counts
        $app = Start-App $program $data @{} 'light' '1366,900'
        $docsRoot = Join-Path $data 'Dosyalar'
        foreach ($n in $counts) {
            $concNo = "2026/$(500 + $n)"
            $search = Find-One $app 'Dosyalarda ara' $CT::Edit
            Set-Text $search $concNo
            Start-Sleep -Milliseconds 350
            Click-Name $app "$concNo — Belge testi $n tarafli" $CT::Button 0 250
            $null = Find-One $app 'Dosyayı kaydet'
            Click-Name $app 'Teklif formu' $CT::Button 0 200
            Click-Name $app 'Teklifleri oluştur' $CT::Button 0 100
            Wait-And-Close-Result $app 45000

            $caseDir = Join-Path $docsRoot ("Uzl.No." + ($concNo -replace '/', '-') + "\Teklifler")
            $docxs = @(Get-ChildItem -LiteralPath $caseDir -Filter '*.docx' -ErrorAction SilentlyContinue | Sort-Object Name)
            $pdfs = @(Get-ChildItem -LiteralPath $caseDir -Filter '*.pdf' -ErrorAction SilentlyContinue | Sort-Object Name)
            Check ($docxs.Count -eq $n -and $pdfs.Count -eq $n) "Teklif ($n taraf): $n DOCX ($($docxs.Count)) ve $n PDF ($($pdfs.Count)) olustu"
            $allOk = $true
            foreach ($d in $docxs) {
                $p = [IO.Path]::ChangeExtension($d.FullName, '.pdf')
                try {
                    $dt = (Read-DocxText $d.FullName) -replace '\s+', ' '
                    $pt = (Read-PdfText $p) -replace '\s+', ' '
                    if ($dt.IndexOf($concNo) -lt 0 -or $pt.IndexOf($concNo) -lt 0 -or $dt.IndexOf("Ornek$n") -lt 0 -or $pt.IndexOf("Ornek$n") -lt 0) {
                        $allOk = $false
                        "    [detay] Eksik metin: $($d.Name)"
                    }
                } catch {
                    $allOk = $false
                    "    [detay] Okuma hatasi: $($d.Name) -> $($_.Exception.Message)"
                }
            }
            Check $allOk "Teklif ($n taraf): tum $n DOCX ve PDF acildi, dosya no ve taraf adini iceriyor"

            Click-Name $app 'Anasayfaya dön' $CT::Button 0 250
            $null = Find-One $app 'Dosyalarda ara'
        }
        Stop-App $app
        $app = $null
    }
} finally {
    if ($app) { Stop-App $app }
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}

"Belge dugme denetimi: $script:Pass gecti, $script:Fail kaldi."
exit ([int]($script:Fail -gt 0))
