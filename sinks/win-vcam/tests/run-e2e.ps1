param(
    [switch]$SkipBuild,
    [switch]$SkipMatrix,
    [switch]$SkipRegistrationCycle
)

# End-to-end tests for the phone-as-webcam Windows virtual camera.
# Requires: Windows x64, VS 2022 Build Tools, ffmpeg (dshow), Python 3.
# Builds, registers per-user (HKCU) and drives ffmpeg against the camera with
# the synthetic publisher in build\bin\vcam-shm-pub.exe. Leaves the camera
# registered on success (run unregister.ps1 to remove it).

$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
$binDir = Join-Path $root 'build\bin'
$pubExe = Join-Path $binDir 'vcam-shm-pub.exe'
$checker = Join-Path $PSScriptRoot 'check_frames.py'
$deviceName = 'phone-as-webcam Virtual Camera'
$outDir = Join-Path $root 'out\e2e'
$ffmpeg = (Get-Command ffmpeg -ErrorAction Stop).Source
$python = (Get-Command python -ErrorAction Stop).Source
New-Item -ItemType Directory -Force -Path $outDir | Out-Null

$script:passed = 0

function Write-Step([string]$text) {
    Write-Output ''
    Write-Output "=== $text ==="
}

function Assert([bool]$condition, [string]$message) {
    if (-not $condition) {
        throw "ASSERT FAILED: $message"
    }
}

function Invoke-Check([string[]]$checkArgs) {
    $lines = & $python $checker @checkArgs
    $code = $LASTEXITCODE
    $lines | ForEach-Object { Write-Output "  $_" }
    if ($code -ne 0) {
        throw "frame check failed: $($checkArgs -join ' ')"
    }
}

function Start-Tracked([string]$filePath, [string]$argLine, [string]$errPath) {
    # Start-Process -PassThru + RedirectStandardError: cache Handle so ExitCode
    # stays readable after the process exits (Windows PowerShell 5.1 quirk).
    $proc = Start-Process -FilePath $filePath -ArgumentList $argLine -PassThru -WindowStyle Hidden -RedirectStandardError $errPath
    $null = $proc.Handle
    return $proc
}

function Invoke-Ffmpeg([string]$argLine, [string]$errPath, [int]$timeoutMs = 30000) {
    # Run ffmpeg via Start-Process so its stderr never turns into a PowerShell
    # native-command error record under ErrorActionPreference=Stop.
    $proc = Start-Tracked $ffmpeg $argLine $errPath
    if (-not $proc.WaitForExit($timeoutMs)) {
        $proc.Kill()
        throw "ffmpeg timed out: $argLine"
    }
    return $proc.ExitCode
}

function Invoke-Capture([string]$size, [string]$pixFmt, [int]$count, [string]$rawPath, [string]$errPath) {
    $argLine = "-hide_banner -loglevel error -f dshow -video_size $size -framerate 30 -pixel_format $pixFmt " +
               "-i `"video=$deviceName`" -frames:v $count -pix_fmt rgb24 -f rawvideo -y `"$rawPath`""
    $code = Invoke-Ffmpeg $argLine $errPath
    if ($code -ne 0) {
        $err = Get-Content -LiteralPath $errPath -Raw -ErrorAction SilentlyContinue
        throw "ffmpeg capture failed ($code): $err"
    }
}

function Start-Capture([string]$size, [string]$pixFmt, [int]$count, [string]$rawPath, [string]$errPath) {
    $argLine = "-hide_banner -loglevel error -f dshow -video_size $size -framerate 30 -pixel_format $pixFmt " +
               "-i `"video=$deviceName`" -frames:v $count -pix_fmt rgb24 -f rawvideo -y `"$rawPath`""
    return Start-Tracked $ffmpeg $argLine $errPath
}

function Start-Publisher([string[]]$pubArgs) {
    $proc = Start-Process -FilePath $pubExe -ArgumentList $pubArgs -PassThru -WindowStyle Hidden
    $null = $proc.Handle
    return $proc
}

function Wait-ProcessOk($proc, [string]$label) {
    if (-not $proc.WaitForExit(60000)) {
        $proc.Kill()
        throw "$label timed out"
    }
    if ($proc.ExitCode -ne 0) {
        throw "$label exited with code $($proc.ExitCode)"
    }
}

function Wait-CaptureOk($proc, [string]$label) {
    if (-not $proc.WaitForExit(30000)) {
        $proc.Kill()
        throw "$label timed out"
    }
    if ($proc.ExitCode -ne 0) {
        throw "$label exited with code $($proc.ExitCode)"
    }
}

function Get-ListDevicesOutput {
    $errPath = Join-Path $outDir 'list_devices.txt'
    $null = Invoke-Ffmpeg '-hide_banner -list_devices true -f dshow -i dummy' $errPath 15000
    return (Get-Content -LiteralPath $errPath -Raw -ErrorAction SilentlyContinue)
}

# ---------------------------------------------------------------------------
Write-Step 'T0: build and register (per-user HKCU)'
if (-not $SkipBuild) {
    & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root 'build.ps1') | Out-Host
    Assert ($LASTEXITCODE -eq 0) 'build.ps1 failed'
}
Assert (Test-Path -LiteralPath $pubExe) 'vcam-shm-pub.exe missing (build first)'
$regOut = & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root 'register.ps1') 2>&1
$regOut | ForEach-Object { Write-Output "  $_" }
Assert ($LASTEXITCODE -eq 0) 'register.ps1 failed'

# ---------------------------------------------------------------------------
Write-Step 'T1: ffmpeg dshow enumeration'
$list = Get-ListDevicesOutput
Assert ($list -match [regex]::Escape("`"$deviceName`" (video)")) 'device not listed by ffmpeg dshow'
Assert ($list -match '0F241BBE-9594-467C-8A75-FC7EB34C4E83') 'device alternative name missing'
($list -split "`n" | Select-String -Pattern 'phone-as-webcam' -Context 0,1 | Select-Object -First 1) | ForEach-Object {
    Write-Output "  $($_.Line.Trim())"
    $_.Context.PostContext | ForEach-Object { Write-Output "  $($_.Trim())" }
}
$script:passed++

$mappingName = 'phone_as_webcam_nv12_v1'
$mappingPath = Join-Path (Join-Path ([IO.Path]::GetTempPath()) 'shared_memory-rs') $mappingName

# ---------------------------------------------------------------------------
Write-Step 'T2: host absent -> black frames paced at ~30 fps'
if (Test-Path -LiteralPath $mappingPath) {
    throw "pre-existing mapping file '$mappingPath' found; stop the phone-as-webcam host or remove the stale file before running this test"
}
$raw = Join-Path $outDir 't2_black.raw'
$watch = [Diagnostics.Stopwatch]::StartNew()
Invoke-Capture '640x360' 'bgr24' 150 $raw (Join-Path $outDir 't2.err')
$watch.Stop()
$elapsed = $watch.Elapsed.TotalSeconds
Write-Output ("  ffmpeg 150 frames 640x360 bgr24: elapsed={0:N2}s (5.00s of stream at 30 fps + startup/shutdown)" -f $elapsed)
Assert ($elapsed -ge 4.6 -and $elapsed -le 8.0) "unexpected capture duration ${elapsed}s (pacing off?)"
Invoke-Check @('black', $raw, '640', '360')
$script:passed++

# ---------------------------------------------------------------------------
Write-Step 'T3: host present -> live quad frames (1280x720 RGB24 path)'
$p = Start-Publisher @('--pattern', 'quad', '--width', '1280', '--height', '720', '--seconds', '4', '--quiet')
Start-Sleep -Milliseconds 500
$raw = Join-Path $outDir 't3_quad.raw'
Invoke-Capture '1280x720' 'bgr24' 24 $raw (Join-Path $outDir 't3.err')
Wait-ProcessOk $p 'T3 publisher'
Invoke-Check @('quad', $raw, '1280', '720')
$script:passed++

# ---------------------------------------------------------------------------
Write-Step 'T4: host appears mid-stream (1280x720 scaled to 640x360)'
$raw = Join-Path $outDir 't4_appear.raw'
$cap = Start-Capture '640x360' 'bgr24' 105 $raw (Join-Path $outDir 't4.err')
Start-Sleep -Milliseconds 1000
$p = Start-Publisher @('--pattern', 'quad', '--width', '1280', '--height', '720', '--seconds', '1.6', '--quiet')
Wait-ProcessOk $p 'T4 publisher'
Wait-CaptureOk $cap 'T4 capture'
Invoke-Check @('appear', $raw, '640', '360', '--min-each', '10')
$script:passed++

# ---------------------------------------------------------------------------
Write-Step 'T5: another reader holds the lock -> black, then live after release'
$raw = Join-Path $outDir 't5_lock.raw'
$p = Start-Publisher @('--pattern', 'solid', '--color', '0,255,0', '--seconds', '5.5', '--reader-lock', '2500', '--quiet')
Start-Sleep -Milliseconds 200
Invoke-Capture '640x360' 'bgr24' 120 $raw (Join-Path $outDir 't5.err')
Wait-ProcessOk $p 'T5 publisher'
Invoke-Check @('lock', $raw, '640', '360', '--min-each', '15')
$script:passed++

# ---------------------------------------------------------------------------
Write-Step 'T6: host restart with new geometry (640x480 yellow -> 1920x1080 cyan)'
$raw = Join-Path $outDir 't6_geom.raw'
$cap = Start-Capture '640x360' 'bgr24' 165 $raw (Join-Path $outDir 't6.err')
Start-Sleep -Milliseconds 800
$p1 = Start-Publisher @('--pattern', 'solid', '--color', '255,255,0', '--width', '640', '--height', '480', '--seconds', '1.5', '--quiet')
Wait-ProcessOk $p1 'T6 publisher 1'
Start-Sleep -Milliseconds 250
$p2 = Start-Publisher @('--pattern', 'solid', '--color', '0,255,255', '--width', '1920', '--height', '1080', '--seconds', '1.5', '--quiet')
Wait-ProcessOk $p2 'T6 publisher 2'
Wait-CaptureOk $cap 'T6 capture'
Invoke-Check @('geom', $raw, '640', '360', '--min-each', '10')
$script:passed++

# ---------------------------------------------------------------------------
Write-Step 'T7: clean stop releases the reader lock; second session reopens'
$raw1 = Join-Path $outDir 't7_first.raw'
$raw2 = Join-Path $outDir 't7_second.raw'
$p = Start-Publisher @('--pattern', 'solid', '--color', '255,0,255', '--seconds', '8', '--quiet')
Start-Sleep -Milliseconds 400

function Invoke-LockProbe([string]$label, [string]$stdoutPath) {
    $probe = Start-Process -FilePath $pubExe -ArgumentList @('--try-reader-lock') -PassThru -WindowStyle Hidden -RedirectStandardOutput $stdoutPath
    $null = $probe.Handle
    if (-not $probe.WaitForExit(5000)) {
        $probe.Kill()
        throw "lock probe '$label' timed out"
    }
    $text = (Get-Content -LiteralPath $stdoutPath -Raw -ErrorAction SilentlyContinue).Trim()
    Write-Host "  lock probe ${label}: exit=$($probe.ExitCode) $text"
    return $probe.ExitCode
}

$code = Invoke-LockProbe 'before camera' (Join-Path $outDir 't7_probe_before.txt')
Assert ($code -eq 0) "reader lock should be free before the camera starts (exit $code)"

$cap1 = Start-Capture '640x360' 'bgr24' 60 $raw1 (Join-Path $outDir 't7_cap1.err')
Start-Sleep -Milliseconds 900
$code = Invoke-LockProbe 'while camera captures' (Join-Path $outDir 't7_probe_during.txt')
Assert ($code -eq 3) "reader lock should be held while the camera captures (exit $code)"
Wait-CaptureOk $cap1 'T7 capture 1'
Invoke-Check @('solid', $raw1, '640', '360', '--rgb', '255,0,255', '--tolerance', '20')

$code = Invoke-LockProbe 'after camera stopped' (Join-Path $outDir 't7_probe_after.txt')
Assert ($code -eq 0) "reader lock should be released after the camera stops (exit $code)"

Invoke-Capture '320x240' 'bgr24' 12 $raw2 (Join-Path $outDir 't7_cap2.err')
Invoke-Check @('solid', $raw2, '320', '240', '--rgb', '255,0,255', '--tolerance', '20')
Wait-ProcessOk $p 'T7 publisher'
$script:passed++

# ---------------------------------------------------------------------------
if (-not $SkipMatrix) {
    Write-Step 'T8: all 20 caps (5 sizes x 4 pixel formats), scaled 1280x720 quad source'
    $p = Start-Publisher @('--pattern', 'quad', '--width', '1280', '--height', '720', '--seconds', '40', '--quiet')
    Start-Sleep -Milliseconds 500
    $sizes = @('1280x720', '640x480', '1920x1080', '640x360', '320x240')
    $formats = @('nv12', 'yuyv422', 'bgr0', 'bgr24')
    $matrixWatch = [Diagnostics.Stopwatch]::StartNew()
    foreach ($size in $sizes) {
        $w, $h = $size.Split('x')
        foreach ($fmt in $formats) {
            $raw = Join-Path $outDir "t8_${size}_${fmt}.raw"
            $rgb = Join-Path $outDir "t8_${size}_${fmt}.rgb"
            $err = Join-Path $outDir "t8_${size}_${fmt}.err"
            $captureArgs = "-hide_banner -loglevel error -f dshow -video_size $size -framerate 30 -pixel_format $fmt " +
                           "-i `"video=$deviceName`" -frames:v 3 -pix_fmt $fmt -f rawvideo -y `"$raw`""
            if ((Invoke-Ffmpeg $captureArgs $err) -ne 0) { throw "matrix capture failed: $size $fmt" }
            $convertArgs = "-hide_banner -loglevel error -f rawvideo -pix_fmt $fmt -s $size -i `"$raw`" -frames:v 3 " +
                           "-pix_fmt rgb24 -f rawvideo -y `"$rgb`""
            if ((Invoke-Ffmpeg $convertArgs $err) -ne 0) { throw "matrix convert failed: $size $fmt" }
            $result = & $python $checker quad $rgb $w $h
            if ($LASTEXITCODE -ne 0) { throw "matrix check failed: $size $fmt`: $result" }
            Write-Output ("  {0,-9} {1,-8} {2}" -f $size, $fmt, $result)
            Remove-Item -LiteralPath $raw, $rgb -Force
        }
    }
    $matrixWatch.Stop()
    Write-Output ("  matrix capture time: {0:N1}s" -f $matrixWatch.Elapsed.TotalSeconds)
    Wait-ProcessOk $p 'T8 publisher'
    $script:passed++
}

# ---------------------------------------------------------------------------
Write-Step 'T8b: non-64-aligned host geometry (322x182 -> slot_stride != slot_size)'
$raw = Join-Path $outDir 't8b_stride.raw'
$p = Start-Publisher @('--pattern', 'solid', '--color', '40,80,200', '--width', '322', '--height', '182', '--seconds', '3', '--quiet')
Start-Sleep -Milliseconds 500
Invoke-Capture '320x240' 'bgr24' 15 $raw (Join-Path $outDir 't8b.err')
Wait-ProcessOk $p 'T8b publisher'
Invoke-Check @('solid', $raw, '320', '240', '--rgb', '40,80,200', '--tolerance', '20')
$script:passed++

# ---------------------------------------------------------------------------
Write-Step 'T8c: corrupt magic mapping is rejected (black), then a valid mapping recovers'
$raw = Join-Path $outDir 't8c_badmagic.raw'
$p = Start-Publisher @('--pattern', 'quad', '--width', '1280', '--height', '720', '--seconds', '2.5', '--bad-magic', '--quiet')
Start-Sleep -Milliseconds 500
Invoke-Capture '640x360' 'bgr24' 15 $raw (Join-Path $outDir 't8c.err')
Wait-ProcessOk $p 'T8c bad-magic publisher'
Invoke-Check @('black', $raw, '640', '360')
$raw = Join-Path $outDir 't8c_recover.raw'
$p = Start-Publisher @('--pattern', 'quad', '--width', '1280', '--height', '720', '--seconds', '2.5', '--quiet')
Start-Sleep -Milliseconds 500
Invoke-Capture '640x360' 'bgr24' 12 $raw (Join-Path $outDir 't8c_recover.err')
Wait-ProcessOk $p 'T8c recovery publisher'
Invoke-Check @('quad', $raw, '640', '360')
$script:passed++

# ---------------------------------------------------------------------------
if (-not $SkipRegistrationCycle) {
    Write-Step 'T9: unregister removes device; re-register restores it'
    & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root 'unregister.ps1') | ForEach-Object { Write-Output "  $_" }
    Assert ($LASTEXITCODE -eq 0) 'unregister.ps1 failed'
    $list = Get-ListDevicesOutput
    Assert (-not ($list -match [regex]::Escape($deviceName))) 'device still enumerated after unregister'
    Assert (-not (Test-Path -LiteralPath 'HKCU:\Software\Classes\CLSID\{0F241BBE-9594-467C-8A75-FC7EB34C4E83}')) 'CLSID key still present after unregister'
    Assert (-not (Test-Path -LiteralPath 'HKCU:\Software\Classes\CLSID\{860BB310-5D01-11d0-BD3B-00A0C911CE86}\Instance\{0F241BBE-9594-467C-8A75-FC7EB34C4E83}')) 'category instance key still present after unregister'
    Write-Output '  after unregister: device absent from ffmpeg dshow enumeration and both HKCU keys removed'
    & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root 'register.ps1') | ForEach-Object { Write-Output "  $_" }
    Assert ($LASTEXITCODE -eq 0) 'register.ps1 failed'
    $list = Get-ListDevicesOutput
    Assert ($list -match [regex]::Escape("`"$deviceName`" (video)")) 'device not enumerated after re-register'
    Invoke-Capture '320x240' 'bgr24' 6 (Join-Path $outDir 't9_after_register.raw') (Join-Path $outDir 't9.err')
    Invoke-Check @('black', (Join-Path $outDir 't9_after_register.raw'), '320', '240')
    $script:passed++
}

Write-Output ''
Write-Output "ALL TESTS PASSED ($($script:passed) test groups)"
