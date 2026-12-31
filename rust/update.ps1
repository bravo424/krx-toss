# Gets the latest code, rebuilds, downloads new data and opens the profit report. Safe to run any time.
#   powershell -ExecutionPolicy Bypass -File C:\Users\<you>\krx-toss-trading\rust\update.ps1
$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

function Step($what, [scriptblock]$do) {
    Write-Host "`n== $what"
    & $do
    if ($LASTEXITCODE -ne 0) { throw "$what failed; see the message above." }
}

$sra = ".\target\release\sra.exe"
Step "Getting the latest code" { git pull --ff-only }
Step "Building" { cargo build --release }
Step "Fetching trades from Toss" { & $sra fetch-trades --creds ..\config\creds.csv --from 20260801 }
if (Test-Path config\krx_key.txt) {
    Step "Fetching KRX prices" { & $sra fetch-krx --key-file config\krx_key.txt --from 20160104 }
    Step "Checking the price data" { & $sra check }
}
Step "Building the profit report" { & $sra pnl --db ..\data\blotter.sqlite }
Invoke-Item data\pnl\report.html
