[CmdletBinding()]
param(
    [Parameter(Mandatory, Position=0)][string[]]$Path,
    [Parameter(Mandatory)][string]$ReportDirectory,
    [string]$KasperskyCli
)
$ErrorActionPreference = 'Stop'
if (-not $KasperskyCli) {
    $productRoot = Join-Path ${env:ProgramFiles(x86)} 'Kaspersky Lab'
    $candidates = Get-ChildItem -LiteralPath $productRoot -Directory |
        Where-Object Name -Match '^Kaspersky \d' |
        Sort-Object -Property Name -Descending |
        ForEach-Object { Join-Path $_.FullName 'avp.com' }
    $KasperskyCli = $candidates | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } |
        Select-Object -First 1
}
if (-not $KasperskyCli -or -not (Test-Path -LiteralPath $KasperskyCli -PathType Leaf)) {
    throw 'Kaspersky CLI is unavailable. No artifacts were approved.'
}
$reportRoot = (New-Item -ItemType Directory -Force -Path $ReportDirectory).FullName
foreach ($item in $Path) {
    $file = Get-Item -LiteralPath $item
    if ($file.PSIsContainer -or $file.Extension -notin '.exe','.apk') {
        throw "Expected an EXE or APK file: $item"
    }
    $hashBefore = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
    $report = Join-Path $reportRoot ("{0}-{1}.txt" -f $file.BaseName, [guid]::NewGuid().ToString('N'))
    & $KasperskyCli SCAN $file.FullName '/i0' '/fa' "/RA:$report" | Out-Host
    $scanExit = $LASTEXITCODE
    if ($scanExit -ne 0 -or -not (Test-Path -LiteralPath $report -PathType Leaf)) {
        throw "Kaspersky did not verify $($file.Name). Scan exit $scanExit. Report: $report"
    }
    $lines = Get-Content -LiteralPath $report
    $status = @('Total detected','Suspicions','Total skipped','Password protected','Corrupted','Errors')
    foreach ($field in $status) {
        if (-not ($lines -match "^;\s*$([regex]::Escape($field)):\s*0\s*$")) {
            throw "Kaspersky scan failed the $field check. Report: $report"
        }
    }
    $name = [regex]::Escape($file.FullName)
    if (-not ($lines -match "^\S+ .+\t$name\tok\s*$")) {
        throw "Kaspersky did not report this exact file as scanned and OK. Report: $report"
    }
    $hashAfter = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
    if ($hashAfter -ne $hashBefore) { throw "File changed during scan: $($file.FullName)" }
    [pscustomobject]@{ Path=$file.FullName; SHA256=$hashAfter; Report=$report }
}
