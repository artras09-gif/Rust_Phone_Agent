[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$ReportDirectory,
    [switch]$RedmiUsb,
    [string]$Apk = 'dist\PhoneHub.apk'
)
$ErrorActionPreference = 'Stop'
$reportRoot=(New-Item -ItemType Directory -Force -Path $ReportDirectory).FullName
Push-Location $PSScriptRoot
try {
    cargo build --locked --bins
    if($LASTEXITCODE -ne 0){throw 'Cargo build failed'}
    $buildOutput = @(& cargo test --locked --no-run --message-format json)
    if($LASTEXITCODE -ne 0){throw 'Cargo test compilation failed'}
    $testArtifacts = @($buildOutput | ForEach-Object { $_ | ConvertFrom-Json } |
        Where-Object { $_.executable -and $_.profile.test })
    if($testArtifacts.Count -eq 0){throw 'No test executables found'}
    $uri=(Get-Item -LiteralPath 'target\debug\check_usb.exe').FullName
    $regular=(Get-Item -LiteralPath 'target\debug\PhoneHubUsb.exe').FullName
    $apkArtifact=(Get-Item -LiteralPath $Apk).FullName
    $artifacts=@($testArtifacts.executable) + @($regular,$uri,$apkArtifact)
    $verified = @(& .\Test-PhoneHubArtifact.ps1 -Path $artifacts -ReportDirectory $reportRoot)
    $verified | ConvertTo-Json | Set-Content -Encoding utf8 (Join-Path $reportRoot 'verified.json')

    function Assert-ScannedFileUnchanged([string]$FilePath) {
        $full=(Get-Item -LiteralPath $FilePath).FullName
        $expected=$verified | Where-Object Path -eq $full
        if(!$expected -or (Get-FileHash -LiteralPath $full).Hash -ne $expected.SHA256) {
            throw "File has changed since Kaspersky scan: $full"
        }
    }

    foreach($test in $testArtifacts) {
        Assert-ScannedFileUnchanged $test.executable
        $result=Start-Process -FilePath $test.executable -NoNewWindow -Wait -PassThru
        if($result.ExitCode -ne 0) {throw "Unit tests failed: $($test.target.name)"}
    }

    if($RedmiUsb) {
        if(Get-Process adb -ErrorAction SilentlyContinue){throw 'ADB is running. Hardware check postponed.'}
        $main=($testArtifacts | Where-Object {$_.target.name -eq 'PhoneHubUsb'}).executable
        if(!$main) {throw 'Main test executable missing'}
        $originalLocal=$env:LOCALAPPDATA
        try {
            $env:PHONEHUB_TEST_SANDBOX = Join-Path $reportRoot ([guid]::NewGuid().ToString('N'))
            $env:LOCALAPPDATA=(New-Item -ItemType Directory -Path $env:PHONEHUB_TEST_SANDBOX).FullName
            $env:PHONEHUB_TEST_FILE=Join-Path $env:LOCALAPPDATA ('PhoneHub-QA-'+[guid]::NewGuid().ToString('N')+'.txt')
            [IO.File]::WriteAllText($env:PHONEHUB_TEST_FILE,("PhoneHub USB queue test."+[Environment]::NewLine)*1700)
            Assert-ScannedFileUnchanged $main
            $result=Start-Process -FilePath $main -ArgumentList 'scheduled_transfer_over_usb --ignored --nocapture' -NoNewWindow -Wait -PassThru
            if($result.ExitCode -ne 0){throw 'USB queue test failed'}
            Assert-ScannedFileUnchanged $uri
            & $uri verify $env:PHONEHUB_TEST_FILE
            if($LASTEXITCODE -ne 0){throw 'USB file comparison failed'}
        } finally {
            $env:LOCALAPPDATA=$originalLocal
            Remove-Item Env:PHONEHUB_TEST_SANDBOX,Env:PHONEHUB_TEST_FILE -ErrorAction SilentlyContinue
        }
    }
} finally {
    Pop-Location
}
