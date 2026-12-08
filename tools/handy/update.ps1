# Handy-Fork: auf eine neue Starling-Preview umziehen, in der Cloud bauen, aufs Handy spielen.
#
# Ablauf (jeder Schritt fragt nach, bevor er etwas veroeffentlicht):
#   1. Tag der neuen Preview holen (flach).
#   2. Neuen Snapshot-Commit bauen: Baum des Tags ohne .github, Eltern = alter Snapshot.
#      Lokaler Tag snap/<neu>.
#   3. Eigene Commits umsetzen: git rebase --onto snap/<neu> snap/<alt> handy.
#   4. Optional: Welten vom Handy sichern (adb, Ziel ausserhalb des Repos).
#   5. Pushen (handy -> main von starling-handy), Cloud-Build starten, warten, APK holen,
#      per adb installieren.
#
# Beispiel:
#   .\tools\handy\update.ps1 -Old preview-2026.12.05 -New preview-2026.12.12 -Backup
#
# Hinweis: Dieser Checkout braucht fuer den Rebase lange Windows-Pfade
# (git config core.longpaths true), sonst fehlen Dateien im Arbeitsordner.
param(
    [Parameter(Mandatory = $true)][string]$Old,
    [Parameter(Mandatory = $true)][string]$New,
    [switch]$Backup,
    [string]$BackupDir = (Join-Path $PSScriptRoot "..\..\..\backup"),
    [string]$Serial = "",
    [string]$Profile = "fast"
)
$ErrorActionPreference = "Stop"
$repo = "GamingDoenerOnCrack/starling-handy"
$package = "io.github.juanluci.starling.dev"
$device = @()
if ($Serial) { $device = @("-s", $Serial) }

function Confirm-Step([string]$what) {
    $answer = Read-Host "$what  [j/N]"
    if ($answer -notin @("j", "J", "ja", "y")) { throw "Abgebrochen vor: $what" }
}
function Invoke-Git([string[]]$Arguments) {
    & git @Arguments
    if ($LASTEXITCODE -ne 0) { throw "git $($Arguments -join ' ') schlug fehl" }
}

Push-Location (Join-Path $PSScriptRoot "..\..")
try {
    if ((git config user.email) -ne "GamingDoenerOnCrack@users.noreply.github.com") {
        throw "git user.email ist nicht die noreply-Adresse (siehe CLAUDE.md)."
    }
    if (git status --porcelain --untracked-files=no | Select-String -NotMatch "^ D ") {
        throw "Es gibt nicht committete Aenderungen. Erst aufraeumen."
    }

    # 1 + 2: neuer Snapshot
    Invoke-Git @("fetch", "--depth", "1", "origin", "tag", $New)
    $index = Join-Path ([System.IO.Path]::GetTempPath()) "handy-snapshot.index"
    $env:GIT_INDEX_FILE = $index
    try {
        Invoke-Git @("read-tree", "$New^{tree}")
        & git rm -r --cached -q --ignore-unmatch .github | Out-Null
        $tree = (git write-tree).Trim()
    } finally {
        Remove-Item Env:\GIT_INDEX_FILE
        Remove-Item -ErrorAction SilentlyContinue $index
    }
    $parent = (git rev-parse "snap/$Old").Trim()
    $snapshot = (git commit-tree $tree -p $parent -m "Upstream-Snapshot: Starling $New").Trim()
    Invoke-Git @("tag", "snap/$New", $snapshot)
    Write-Host "Snapshot snap/$New = $snapshot"

    # 3: eigene Commits umsetzen
    Invoke-Git @("checkout", "handy")
    & git rebase --onto "snap/$New" "snap/$Old" handy
    if ($LASTEXITCODE -ne 0) {
        throw "Rebase hat Konflikte. Loesen, 'git rebase --continue', dann das Script ab Schritt 4 neu."
    }
    git diff --stat "snap/$New..handy"
    Confirm-Step "Sind oben nur eigene Dateien zu sehen?"

    # 4: Welten sichern
    if ($Backup) {
        New-Item -ItemType Directory -Force $BackupDir | Out-Null
        $target = Join-Path $BackupDir "starling-dev-saves-$New.tar"
        & adb @device exec-out "tar -cf - -C /sdcard/Android/data/$package/files saves" > $target
        Write-Host "Welten gesichert: $target"
    }

    # 5: pushen, bauen, installieren
    Confirm-Step "handy nach main von $repo pushen (oeffentlich)?"
    Invoke-Git @("-c", "credential.helper=", "-c", "credential.helper=!gh auth git-credential", "push", "--force-with-lease", "handy", "handy:main")
    & gh workflow run handy-android.yml -R $repo -f "profile=$Profile"
    Start-Sleep -Seconds 10
    $run = (gh run list -R $repo -w handy-android.yml -L 1 --json databaseId -q ".[0].databaseId").Trim()
    Write-Host "Cloud-Build $run laeuft ..."
    & gh run watch $run -R $repo --exit-status
    if ($LASTEXITCODE -ne 0) { throw "Cloud-Build fehlgeschlagen: gh run view $run -R $repo --log-failed" }
    $download = Join-Path ([System.IO.Path]::GetTempPath()) "handy-apk-$run"
    & gh run download $run -R $repo -n starling-handy-apk -D $download
    $apk = Get-ChildItem $download -Filter *.apk | Select-Object -First 1
    Confirm-Step "$($apk.Name) aufs Handy installieren?"
    & adb @device install -r $apk.FullName
} finally {
    Pop-Location
}
