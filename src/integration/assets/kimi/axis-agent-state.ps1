# installed by axis
# managed by axis; reinstalling or updating the integration overwrites this file.
# add custom hooks beside this file instead of editing it.
# AXIS_INTEGRATION_ID=kimi
# AXIS_INTEGRATION_VERSION=6

param([string]$Action = "")

if (@("session", "working", "blocked", "idle") -notcontains $Action) { exit 0 }
if ($env:AXIS_ENV -ne "1") { exit 0 }
if ([string]::IsNullOrWhiteSpace($env:AXIS_PANE_ID) -or [string]::IsNullOrWhiteSpace($env:AXIS_BIN_PATH)) { exit 0 }

$inputText = [Console]::In.ReadToEnd()
try {
    $payload = if ([string]::IsNullOrWhiteSpace($inputText)) { $null } else { $inputText | ConvertFrom-Json }
} catch {
    $payload = $null
}

$seq = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
$sessionId = if ($null -ne $payload -and -not [string]::IsNullOrWhiteSpace($payload.session_id)) { $payload.session_id } else { $null }

try {
    if ($Action -eq "session") {
        if ([string]::IsNullOrWhiteSpace($sessionId)) { exit 0 }
        & $env:AXIS_BIN_PATH pane report-agent-session $env:AXIS_PANE_ID --source axis:kimi --agent kimi --agent-session-id $sessionId --seq $seq 2>$null | Out-Null
    } else {
        if ([string]::IsNullOrWhiteSpace($sessionId)) {
            & $env:AXIS_BIN_PATH pane report-agent $env:AXIS_PANE_ID --source axis:kimi --agent kimi --state $Action --seq $seq 2>$null | Out-Null
        } else {
            & $env:AXIS_BIN_PATH pane report-agent $env:AXIS_PANE_ID --source axis:kimi --agent kimi --state $Action --agent-session-id $sessionId --seq $seq 2>$null | Out-Null
        }
    }
} catch {
}
