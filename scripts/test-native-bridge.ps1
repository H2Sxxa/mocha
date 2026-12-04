param(
    [string[]]$Jdks = @(),
    [switch]$SkipBuild,
    [string]$TargetDir = ''
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$target = if ($TargetDir) {
    $TargetDir
} elseif ($env:CARGO_TARGET_DIR) {
    $env:CARGO_TARGET_DIR
} else {
    'target'
}
if (-not [System.IO.Path]::IsPathRooted($target)) {
    $target = Join-Path $root $target
}
$target = [System.IO.Path]::GetFullPath($target)
$env:CARGO_TARGET_DIR = $target

if ($Jdks.Count -eq 0) {
    if (-not $env:JAVA_HOME) {
        throw 'Pass one or more JDK homes, or set JAVA_HOME.'
    }
    $Jdks = @($env:JAVA_HOME)
}

if (-not $SkipBuild) {
    cargo build -p mocha-cli -p mocha-agent -p mocha-bridge-plugin --offline
    if ($LASTEXITCODE -ne 0) {
        throw 'cargo build failed'
    }
}

cargo run -p mocha-bytecode --example build_bridge_patch -- examples/bridge --offline
if ($LASTEXITCODE -ne 0) {
    throw 'patch generation failed'
}

function Assert-Contains {
    param(
        [string]$Text,
        [string]$Expected,
        [string]$Label
    )
    if ($Text -notlike "*$Expected*") {
        throw "$Label is missing '$Expected':`n$Text"
    }
}

foreach ($jdk in $Jdks) {
    $jdk = (Resolve-Path $jdk).Path
    $name = Split-Path -Leaf $jdk
    $classes = Join-Path $target "bridge-harness-$name"
    New-Item -ItemType Directory -Force $classes | Out-Null

    & (Join-Path $jdk 'bin/javac.exe') -d $classes (Join-Path $root 'examples/bridge/src/BridgeHarness.java')
    if ($LASTEXITCODE -ne 0) {
        throw "javac failed for $jdk"
    }

    $launch = & (Join-Path $target 'debug/mocha.exe') `
        --java (Join-Path $jdk 'bin/java.exe') `
        --agent-lib (Join-Path $target 'debug/mocha_agent.dll') `
        --plugin (Join-Path $target 'debug/mocha_bridge_plugin.dll') `
        launch --patch (Join-Path $root 'examples/bridge') -- `
        -cp $classes BridgeHarness 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw "launch failed for $jdk`n$launch"
    }
    $launchText = $launch -join "`n"
    Assert-Contains $launchText 'hello from rust' "JDK $name launch"
    Assert-Contains $launchText '42' "JDK $name launch"
    Assert-Contains $launchText 'rust:mocha' "JDK $name launch"
    Assert-Contains $launchText '6 bound native method(s)' "JDK $name launch"

    & (Join-Path $jdk 'bin/javac.exe') -d $classes (Join-Path $root 'examples/bridge/src/BridgeAttachHarness.java')
    if ($LASTEXITCODE -ne 0) {
        throw "javac attach harness failed for $jdk"
    }
    $stdout = Join-Path $target "bridge-attach-$name.out"
    $stderr = Join-Path $target "bridge-attach-$name.err"
    Remove-Item $stdout, $stderr -ErrorAction SilentlyContinue
    $process = Start-Process `
        -FilePath (Join-Path $jdk 'bin/java.exe') `
        -ArgumentList '-cp', $classes, 'BridgeAttachHarness' `
        -PassThru -NoNewWindow `
        -RedirectStandardOutput $stdout `
        -RedirectStandardError $stderr
    Start-Sleep -Milliseconds 1200

    $apply = & (Join-Path $target 'debug/mocha.exe') `
        --jcmd (Join-Path $jdk 'bin/jcmd.exe') `
        --java (Join-Path $jdk 'bin/java.exe') `
        --agent-lib (Join-Path $target 'debug/mocha_agent.dll') `
        --plugin (Join-Path $target 'debug/mocha_bridge_plugin.dll') `
        apply --pid $process.Id --patch (Join-Path $root 'examples/bridge') `
        --backend native-agent --timeout-ms 10000 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw "attach failed for $jdk`n$apply"
    }
    $process.WaitForExit()

    $attachText = (Get-Content $stdout) -join "`n"
    Assert-Contains $attachText 'hello from rust' "JDK $name attach"
    Assert-Contains $attachText '42' "JDK $name attach"
    Assert-Contains $attachText 'rust:attach' "JDK $name attach"
    Assert-Contains $attachText 'context:attach' "JDK $name attach"
    Assert-Contains ($apply -join "`n") '6 bound native method(s)' "JDK $name attach"

    Write-Host "JDK $name native bridge ok"
}
