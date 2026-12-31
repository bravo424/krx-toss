# Run once: e-mails the reports every weekday at 14:45 on this UTC+8 PC (15:45 in Korea).
# Holidays are skipped by the program itself. Weekly and monthly reports go out after the last session of each.
#   powershell -ExecutionPolicy Bypass -File register-reports.ps1
$ErrorActionPreference = "Stop"
$sra = Join-Path $PSScriptRoot "target\release\sra.exe"
if (-not (Test-Path $sra)) { throw "Build first: cargo build --release" }
$action = New-ScheduledTaskAction -Execute $sra -WorkingDirectory $PSScriptRoot -Argument "mail --db ..\data\blotter.sqlite --creds ..\config\creds.csv"
$trigger = New-ScheduledTaskTrigger -Weekly -DaysOfWeek Monday, Tuesday, Wednesday, Thursday, Friday -At "14:45"
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 10) -ExecutionTimeLimit (New-TimeSpan -Minutes 30)
Register-ScheduledTask -TaskName "sra-reports" -Action $action -Trigger $trigger -Settings $settings -Description "E-mail SRA reports after the KRX close" -Force | Out-Null
Write-Host "Registered 'sra-reports': weekdays 14:45. Remove it with: Unregister-ScheduledTask -TaskName sra-reports"
