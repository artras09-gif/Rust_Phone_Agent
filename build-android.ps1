param([Parameter(Mandatory)] [string]$Tools, [string]$Apk = "dist/PhoneHub.apk")
$ErrorActionPreference='Continue'
$env:JAVA_HOME=(Get-ChildItem "$Tools\jdk*" -Directory).FullName
$env:Path="$env:JAVA_HOME\bin;$env:Path"
$b="$Tools\android-15"
$platform="$Tools\android-35\android.jar"
$webSocket="$Tools\nv-websocket-client-2.14.jar"
if (!(Test-Path -LiteralPath $webSocket)) {
    Invoke-WebRequest 'https://repo.maven.apache.org/maven2/com/neovisionaries/nv-websocket-client/2.14/nv-websocket-client-2.14.jar' -OutFile $webSocket -ErrorAction Stop
}
if ((Get-FileHash -LiteralPath $webSocket -Algorithm SHA256).Hash -ne 'EED0FB6F5EF5DB17D087039F1E829CFE827363B2863265258A96F0ED323313B7') {
    throw 'Unexpected Android WebSocket library SHA-256'
}
Set-Location $PSScriptRoot
function Invoke-BuildStep($exe) {
    & $exe @args
    if($LASTEXITCODE) {throw "$exe failed"}
}
New-Item -ItemType Directory -Force apkbuild,dist | Out-Null
Invoke-BuildStep "$b\aapt2.exe" compile --dir android/res -o apkbuild/res.zip
Invoke-BuildStep "$b\aapt2.exe" link -I $platform -A android/assets --manifest android/AndroidManifest.xml -o apkbuild/raw.apk apkbuild/res.zip
Invoke-BuildStep "$env:JAVA_HOME\bin\java.exe" -cp "$Tools\kotlinc\lib\*" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler -kotlin-home "$Tools\kotlinc" android/src -classpath "$platform;$webSocket" -d apkbuild/app.jar
Invoke-BuildStep "$env:JAVA_HOME\bin\java.exe" -cp "$Tools\r8.jar" com.android.tools.r8.D8 --min-api 30 --lib $platform --output apkbuild apkbuild/app.jar "$Tools\kotlinc\lib\kotlin-stdlib.jar" $webSocket
Invoke-BuildStep "$env:JAVA_HOME\bin\jar.exe" uf apkbuild/raw.apk -C apkbuild classes.dex
Invoke-BuildStep "$b\zipalign.exe" -f 4 apkbuild/raw.apk apkbuild/aligned.apk
if(!(Test-Path apkbuild/debug.jks)) {
    Invoke-BuildStep "$env:JAVA_HOME\bin\keytool.exe" -genkeypair -keystore apkbuild/debug.jks -storepass android -keypass android -alias debug -keyalg RSA -validity 3650 -dname CN=PhoneHubDebug
}
Invoke-BuildStep "$env:JAVA_HOME\bin\java.exe" -jar "$b\lib\apksigner.jar" sign --ks apkbuild/debug.jks --ks-pass pass:android --out $Apk apkbuild/aligned.apk
Invoke-BuildStep "$env:JAVA_HOME\bin\java.exe" -jar "$b\lib\apksigner.jar" verify --verbose $Apk
