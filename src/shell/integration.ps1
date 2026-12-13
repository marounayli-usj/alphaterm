# alphaterm shell integration for PowerShell (7 and Windows PowerShell 5.1).
# alphaterm reads this file and runs its text as a script block, after your normal profile, so
# the execution policy for script files does not block it. It adds OSC 133 command marks (for
# command blocks), folder reports (OSC 7 and OSC 9;9) and the hidden key the folder panel uses
# to change folder without printing a command.

if ($global:__alphaterm_integrated) { return }
$global:__alphaterm_integrated = $true
$global:__alphaterm_ran = $false
$global:__alphaterm_redraw = $false
$global:__alphaterm_original_prompt = $function:prompt

function global:__alphaterm_osc([string]$payload) {
    "$([char]27)]$payload$([char]7)"
}

function global:prompt {
    # Has to run first: $? only reflects the last command until another statement runs.
    $ok = $global:?
    $out = ''
    if ($global:__alphaterm_ran) {
        $code = 0
        if (-not $ok) {
            # Native programs set $LASTEXITCODE; PowerShell errors leave it untouched, so only
            # trust it when this command changed it.
            $code = 1
            if ($global:LASTEXITCODE -ne $global:__alphaterm_exit_before -and $global:LASTEXITCODE) { $code = $global:LASTEXITCODE }
        }
        $out += __alphaterm_osc "133;D;$code"
        $global:__alphaterm_ran = $false
    }
    $location = $ExecutionContext.SessionState.Path.CurrentLocation
    if ($location.Provider.Name -eq 'FileSystem') {
        $native = $location.ProviderPath
        $url = ($native -replace '\\', '/') -replace '%', '%25'
        if (-not $url.StartsWith('/')) { $url = '/' + $url }
        $out += __alphaterm_osc "7;file://$env:COMPUTERNAME$url"
        $out += __alphaterm_osc "9;9;`"$native`""
    }
    # An in-place redraw is already on its own line, so alphaterm must not start another one.
    if ($global:__alphaterm_redraw) {
        $global:__alphaterm_redraw = $false
        $out += __alphaterm_osc '133;A;inplace=1'
    } else {
        $out += __alphaterm_osc '133;A'
    }
    # Written now, not returned: prompts such as conda's print part of themselves with Write-Host,
    # and that text has to come after the mark to count as prompt instead of command output.
    [Console]::Write($out)
    "$(& $global:__alphaterm_original_prompt)$(__alphaterm_osc '133;B')"
}

if (Get-Module -Name PSReadLine) {
    # Mark the start of a command's output once a non-empty line is submitted.
    $global:__alphaterm_readline = $function:PSConsoleHostReadLine
    if ($global:__alphaterm_readline) {
        function global:PSConsoleHostReadLine {
            $line = & $global:__alphaterm_readline
            if ($line -and $line.Trim()) {
                $global:__alphaterm_ran = $true
                $global:__alphaterm_exit_before = $global:LASTEXITCODE
                [Console]::Write((__alphaterm_osc '133;C'))
            }
            $line
        }
    }

    # Folder panel: alphaterm writes the target folder to a file and presses this key.
    Set-PSReadLineKeyHandler -Chord 'Ctrl+Alt+Shift+F12' -ScriptBlock {
        $file = Join-Path ([IO.Path]::GetTempPath()) "alphaterm\cd-$PID"
        if (Test-Path -LiteralPath $file) {
            $dir = (Get-Content -LiteralPath $file -Raw -Encoding UTF8).Trim()
            Remove-Item -LiteralPath $file -Force
            if ($dir) { Set-Location -LiteralPath $dir }
        }
        $global:__alphaterm_redraw = $true
        [Microsoft.PowerShell.PSConsoleReadLine]::InvokePrompt()
    }
}
