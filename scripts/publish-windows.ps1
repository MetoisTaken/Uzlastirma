param(
    [string]$Configuration = "release",
    # Sınama için: derlemeyi atlayıp verilen exe ile başka bir klasöre paketler.
    [string]$ExePath = "",
    [string]$DistRoot = "",
    # Statik CRT (+crt-static) varsayılan olarak açıktır; temiz Windows PC'lerde VCRUNTIME140.dll gerektirmez.
    [switch]$DynamicCrt,
    # Derlenen EXE üzerinde VCRUNTIME140 ve yerel yol sızıntısı denetimi uygula.
    [switch]$VerifyBinary
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$name = "Uzlastirma-Portable-win-x64"

function Get-FileSha256Lower([string]$Path) {
    # Get-FileHash, PowerShell 7 içinden açılan Windows PowerShell'de bulunamayabiliyor.
    $sha = [Security.Cryptography.SHA256]::Create()
    $stream = [IO.File]::OpenRead((Resolve-Path -LiteralPath $Path).ProviderPath)
    try { return [BitConverter]::ToString($sha.ComputeHash($stream)).Replace("-", "").ToLowerInvariant() }
    finally { $stream.Dispose(); $sha.Dispose() }
}

Push-Location $root
try {
    if ($ExePath) {
        $exe = $ExePath
    }
    else {
        # Kişisel yerel yolları ikiliden temizle ve temiz Windows uyumluluğu için CRT'yi statik bağla.
        $rustFlags = New-Object System.Collections.Generic.List[string]
        if (-not $DynamicCrt) {
            $rustFlags.Add("-C")
            $rustFlags.Add("target-feature=+crt-static")
        }
        $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } elseif ($env:USERPROFILE) { Join-Path $env:USERPROFILE ".cargo" } else { "" }
        $rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } elseif ($env:USERPROFILE) { Join-Path $env:USERPROFILE ".rustup" } else { "" }
        $sysroot = (& rustc --print sysroot 2>$null | Select-Object -First 1)
        $remaps = @(
            @{ From = $root; To = "/uzlastirma" }
            @{ From = $cargoHome; To = "/cargo" }
            @{ From = $rustupHome; To = "/rustup" }
            @{ From = $sysroot; To = "/rustc" }
            @{ From = $env:USERPROFILE; To = "/user" }
        )
        foreach ($r in $remaps) {
            if ($r.From -and $r.From.Trim()) {
                $cleanFrom = $r.From.Trim().TrimEnd('\', '/')
                $rustFlags.Add("--remap-path-prefix=$cleanFrom=$($r.To)")
            }
        }

        $prevEncoded = $env:CARGO_ENCODED_RUSTFLAGS
        $prevRustflags = $env:RUSTFLAGS
        try {
            $env:RUSTFLAGS = $null
            $env:CARGO_ENCODED_RUSTFLAGS = ($rustFlags -join [char]0x1F)
            Write-Host "Rust release derlemesi (LTO + boyut + yol temizleme$(if (-not $DynamicCrt) { ' + statik CRT' })): $root"
            cargo build --release --locked -p uzlastirma-ui
            if ($LASTEXITCODE -ne 0) { throw "cargo build başarısız" }
        }
        finally {
            $env:CARGO_ENCODED_RUSTFLAGS = $prevEncoded
            $env:RUSTFLAGS = $prevRustflags
        }

        $targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root "target" }
        $exe = Join-Path $targetDir "release\Uzlastirma.exe"
    }
    if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { throw "Derlenmiş exe bulunamadı: $exe" }

    if ($VerifyBinary) {
        Write-Host "İkili hijyen denetimi çalıştırılıyor..."
        $bytes = [IO.File]::ReadAllBytes($exe)
        $ascii = [Text.Encoding]::ASCII.GetString($bytes)
        if ($env:USERNAME -and $env:USERNAME -notin @("runneradmin", "Administrator", "SYSTEM")) {
            $userHits = ([regex]::Matches($ascii, [regex]::Escape("Users\" + $env:USERNAME), "IgnoreCase")).Count
            if ($userHits -gt 0) {
                throw "İkili içinde yerel kullanıcı yolu bulundu ($userHits eşleşme)."
            }
        }
        $dumpbin = Get-ChildItem "C:\Program Files*\Microsoft Visual Studio\*\*\VC\Tools\MSVC\*\bin\Hostx64\x64\dumpbin.exe" -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($dumpbin -and -not $DynamicCrt) {
            $deps = (& $dumpbin.FullName /DEPENDENTS $exe) -join "`n"
            if ($deps -match "VCRUNTIME140") {
                throw "İkili hâlâ dinamik VCRUNTIME140.dll bağımlılığı taşıyor!"
            }
            Write-Host "  [tamam] Dinamik VCRUNTIME140 bağımlılığı yok (statik CRT)."
        }
        Write-Host "  [tamam] Yerel kullanıcı yolu sızıntısı yok."
    }

    if (-not $DistRoot) { $DistRoot = Join-Path $root "dist" }
    New-Item -ItemType Directory -Force $DistRoot | Out-Null
    $dist = Join-Path $DistRoot $name

    # Paket geçici bir klasörde hazırlanır. ZIP yalnız bu temiz klasörden üretilir;
    # böylece dist içinde denenmiş bir kopyanın kişisel verileri pakete giremez.
    $stage = Join-Path ([IO.Path]::GetTempPath()) ("uzlastirma-paket-" + [Guid]::NewGuid().ToString("N"))
    $package = Join-Path $stage $name
    $files = @("Uzlastirma.exe", "LICENSE.TXT", "LISANSLAR.txt")
    try {
        New-Item -ItemType Directory -Force $package | Out-Null
        Copy-Item -LiteralPath $exe -Destination (Join-Path $package "Uzlastirma.exe")
        Copy-Item -LiteralPath (Join-Path $root "LICENSE.TXT") -Destination (Join-Path $package "LICENSE.TXT")
        $assets = Join-Path $root "crates\ui\assets"
        $inventory = [IO.File]::ReadAllText((Join-Path $assets "third-party-licenses.txt"))
        $notices = [IO.File]::ReadAllText((Join-Path $assets "third-party-notices.txt"))
        $licenseText = $inventory.TrimEnd() + "`r`n`r`n" + $notices
        [IO.File]::WriteAllText((Join-Path $package "LISANSLAR.txt"), $licenseText, [Text.UTF8Encoding]::new($true))
        $usage = Join-Path $root "KULLANIM.txt"
        if (Test-Path -LiteralPath $usage) {
            Copy-Item -LiteralPath $usage -Destination (Join-Path $package "KULLANIM.txt")
            $files += "KULLANIM.txt"
        }

        $stagedZip = Join-Path $stage "$name.zip"
        Compress-Archive -Path $package -DestinationPath $stagedZip

        # dist klasörü SİLİNMEZ. Program dist içinden çalıştırıldıysa Veriler\, Dosyalar\ ve
        # Templates\ burada durur; yalnız paketin kendi dosyaları değiştirilir.
        New-Item -ItemType Directory -Force $dist | Out-Null
        foreach ($file in $files) {
            $final = Join-Path $dist $file
            $incoming = "$final.yeni"
            Copy-Item -LiteralPath (Join-Path $package $file) -Destination $incoming -Force
            try {
                Move-Item -LiteralPath $incoming -Destination $final -Force
            }
            catch {
                Remove-Item -LiteralPath $incoming -Force -ErrorAction SilentlyContinue
                throw "$file değiştirilemedi. Program açıksa kapatıp yeniden deneyin. Verilere dokunulmadı. ($($_.Exception.Message))"
            }
        }
        $zip = Join-Path $DistRoot "$name.zip"
        Move-Item -LiteralPath $stagedZip -Destination $zip -Force
    }
    finally {
        if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
    }

    # GitHub Releases ve uygulama içi güncelleyici için standart SHA256SUMS.txt üret.
    $exeSha = Get-FileSha256Lower (Join-Path $dist "Uzlastirma.exe")
    $zipSha = Get-FileSha256Lower $zip
    $sumsPath = Join-Path $DistRoot "SHA256SUMS.txt"
    $sumsText = "$zipSha  $name.zip`n$exeSha  Uzlastirma.exe`n"
    [IO.File]::WriteAllText($sumsPath, $sumsText, [Text.UTF8Encoding]::new($false))

    $exeMb = [math]::Round((Get-Item (Join-Path $dist "Uzlastirma.exe")).Length / 1MB, 2)
    $zipMb = [math]::Round((Get-Item $zip).Length / 1MB, 2)
    $kept = @("Veriler", "Dosyalar", "Templates") | Where-Object { Test-Path -LiteralPath (Join-Path $dist $_) }
    Write-Host ""
    Write-Host "Hazır klasör : $dist"
    Write-Host "Hazır ZIP    : $zip"
    Write-Host "SHA256SUMS   : $sumsPath"
    Write-Host "Boyut        : exe $exeMb MB  ·  zip $zipMb MB"
    Write-Host "ZIP SHA-256  : $zipSha"
    Write-Host "EXE SHA-256  : $exeSha"
    if ($kept) { Write-Host "Korunan veri : $($kept -join ', ') (ZIP içine alınmadı)" }
    else { Write-Host "İlk çalıştırmada Veriler\, Dosyalar\ ve Templates\ otomatik oluşturulur." }
}
finally {
    Pop-Location
}
