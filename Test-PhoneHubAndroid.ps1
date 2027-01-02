param(
    [Parameter(Mandatory)] [string]$Tools,
    [Parameter(Mandatory)] [string]$WorkDirectory
)
$ErrorActionPreference = 'Continue'
$env:JAVA_HOME = (Get-ChildItem "$Tools\jdk*" -Directory | Select-Object -First 1).FullName
$env:Path = "$env:JAVA_HOME\bin;$env:Path"
$java = Join-Path $env:JAVA_HOME 'bin\java.exe'
$repo = $PSScriptRoot
$out = (New-Item -ItemType Directory -Force -Path $WorkDirectory).FullName
$logic = @('android\src\RecoveryPolicy.kt', 'android\src\UsbIoWatchdog.kt', 'android\src\KeepAlivePolicy.kt', 'android\src\UsbSessionPolicy.kt')
$tests = @('RecoveryPolicyTest', 'UsbIoWatchdogTest', 'KeepAlivePolicyTest', 'UsbSessionPolicyTest')
$sources = $logic + ($tests | ForEach-Object { "android\tests\$_.kt" })
Push-Location $repo
try {
    $jar = Join-Path $out 'logic-tests.jar'
    & $java -cp "$Tools\kotlinc\lib\*" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler -kotlin-home "$Tools\kotlinc" -include-runtime -d $jar $sources
    if ($LASTEXITCODE) { throw 'Kotlin logic tests did not compile' }
    foreach ($test in $tests) {
        & $java -cp $jar "io.phonehub.usb.${test}Kt"
        if ($LASTEXITCODE) { throw "$test failed" }
        "PASS $test"
    }
} finally {
    Pop-Location
}