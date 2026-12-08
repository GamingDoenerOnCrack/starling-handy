# Handy-Fork: misst das Spiel auf dem Handy an einer festen Stelle (A/B-Vergleich).
#
# Voraussetzung: Starling Dev laeuft mit Steuerung. In sunrise-args.txt (App-Dateien) stehen
#   --control
#   --control-socket <App-Dateien>/ctl.json
#   SUNRISE_CONTROL_PORT=47700
# und man ist in einer Welt. Das Script leitet den Port per adb weiter, liest den Schluessel aus
# ctl.json, teleportiert, setzt die Blickrichtung, wartet, und fragt dann jede Sekunde `perf` ab.
# Ergebnis: eine Zeile pro Lauf in einer CSV-Datei AUSSERHALB des Repos (Standard:
# D:\Horizon_Handy_verbesserung\messungen.csv) und die Rohdaten daneben.
#
# Beispiel:
#   .\tools\handy\measure.ps1 -Label "ultra-fokus" -Position "0 120 0" -Look "0 10" -Seconds 60
#
# Keine Geraetenummer, keine Pfade mit Benutzernamen und keine Schluessel im Repo: die Seriennummer
# kommt aus `adb devices` (oder -Serial), der Schluessel nur zur Laufzeit aus ctl.json.
param(
    [Parameter(Mandatory = $true)][string]$Label,
    [string]$Position = "",
    [string]$Look = "",
    [int]$Seconds = 60,
    [int]$Settle = 15,
    [string]$CtlJson = "/sdcard/Android/data/io.github.juanluci.starling.dev/files/ctl.json",
    [int]$Port = 47700,
    [string]$Serial = "",
    [string[]]$Commands = @(),
    [string]$Out = (Join-Path $PSScriptRoot "..\..\..\messungen.csv")
)
$ErrorActionPreference = "Stop"
$device = @()
if ($Serial) { $device = @("-s", $Serial) }
function Invoke-Adb([string[]]$Arguments) {
    $all = @($device) + @($Arguments)
    & adb @all
    if ($LASTEXITCODE -ne 0) { throw "adb $($Arguments -join ' ') schlug fehl" }
}

Invoke-Adb @("forward", "tcp:$Port", "tcp:$Port") | Out-Null
$ctl = (Invoke-Adb @("shell", "cat", $CtlJson)) -join ""
$token = ($ctl | ConvertFrom-Json).token
if (-not $token) { throw "Kein Schluessel in $CtlJson (laeuft das Spiel mit --control?)" }

$client = [System.Net.Sockets.TcpClient]::new("127.0.0.1", $Port)
$stream = $client.GetStream()
$writer = [System.IO.StreamWriter]::new($stream)
$writer.AutoFlush = $true
$reader = [System.IO.StreamReader]::new($stream)
function Send-Line([string]$line) {
    $writer.WriteLine($line)
    return $reader.ReadLine()
}
function Get-Perf {
    $reply = Send-Line "perf" | ConvertFrom-Json
    foreach ($candidate in @($reply, $reply.result, $reply.data, $reply.ok)) {
        if ($candidate -and ($candidate.PSObject.Properties.Name -contains "fps")) { return $candidate }
    }
    return $reply
}

try {
    Send-Line "auth $token" | Out-Null
    foreach ($command in $Commands) { Write-Host "> $command : $(Send-Line $command)" }
    if ($Position) { Send-Line "tp $Position" | Out-Null }
    if ($Look) { Send-Line "look $Look" | Out-Null }
    Write-Host "Warte $Settle s, bis die Fernsicht steht ..."
    Start-Sleep -Seconds $Settle
    $samples = @()
    for ($i = 0; $i -lt $Seconds; $i++) {
        $p = Get-Perf
        $samples += $p
        if ($i % 10 -eq 0) {
            Write-Host ("{0,3}s  fps {1}  gpu {2} ms  1% {3}  thermal {4}" -f $i, $p.fps, $p.gpu_ms, $p.low_1pct_fps, $p.thermal.status)
        }
        Start-Sleep -Seconds 1
    }
} finally {
    $client.Close()
}

function Get-Average($values) {
    $numbers = @($values | Where-Object { $_ -ne $null } | ForEach-Object { [double]$_ })
    if ($numbers.Count -eq 0) { return "" }
    return [math]::Round(($numbers | Measure-Object -Average).Average, 2)
}
$last = $samples[-1]
$row = [pscustomobject]@{
    zeit        = (Get-Date -Format "yyyy-MM-dd HH:mm:ss")
    label       = $Label
    position    = $Position
    blick       = $Look
    sekunden    = $Seconds
    fps         = Get-Average ($samples | ForEach-Object { $_.fps })
    gpu_ms      = Get-Average ($samples | ForEach-Object { $_.gpu_ms })
    cpu_ms      = Get-Average ($samples | ForEach-Object { $_.cpu_ms })
    low_1pct    = Get-Average ($samples | ForEach-Object { $_.low_1pct_fps })
    worst_ms    = Get-Average ($samples | ForEach-Object { $_.worst_ms })
    thermal     = $last.thermal.status
    headroom    = $last.thermal.headroom
    cpu_celsius = $last.thermal.cpu_celsius
}
$row | Export-Csv -Path $Out -Append -NoTypeInformation -Encoding UTF8
$samples | ConvertTo-Json -Depth 6 | Set-Content -Encoding UTF8 -Path ([System.IO.Path]::ChangeExtension($Out, ".$Label.json"))
$row | Format-List
