#requires -Version 5.1
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$inventory = [IO.File]::ReadAllText((Join-Path $root 'crates\ui\assets\third-party-licenses.txt'))
$separator = ' ' + [char]0x2014 + ' '

Push-Location $root
try {
    $tree = cargo tree --color never --locked -p uzlastirma-ui --target x86_64-pc-windows-msvc --edges normal,no-proc-macro --prefix none --format '{p}|{l}'
    if ($LASTEXITCODE -ne 0) { throw 'cargo tree failed' }
} finally {
    Pop-Location
}

$expected = @($tree | ForEach-Object {
    $package, $license = ($_ -replace ' \(\*\)$', '') -split '\|', 2
    if ($package -match '^uzlastirma-(ui|domain|app-core|documents|persistence|uyap) v\S+ \(') { return }
    if ($package -notmatch '^(\S+) v(\S+)(?: \(.+\))?$' -or -not $license) {
        throw "Missing package or declared license: $_"
    }
    "$($Matches[1]) $($Matches[2])$separator$license"
} | Sort-Object -CaseSensitive -Unique)

$heading = [regex]::Match($inventory, '(?m)^Windows x64 [^\r\n]+\((\d+) Cargo paketi\)\r?$')
if (-not $heading.Success -or [int]$heading.Groups[1].Value -ne $expected.Count) {
    throw "Incorrect Cargo package count. Expected $($expected.Count)."
}
$actual = @($inventory.Substring($heading.Index) -split '\r?\n' |
    Where-Object { $_ -match ('^\S+ \d\S*' + [regex]::Escape($separator)) })
$differences = @(Compare-Object -ReferenceObject $expected -DifferenceObject $actual -CaseSensitive)
if ($differences) {
    $differences | Format-Table -AutoSize | Out-Host
    throw 'The Windows x64 license inventory differs from Cargo.lock.'
}
Write-Output "$($expected.Count) Cargo package names, versions and license expressions match."
