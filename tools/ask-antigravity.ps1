param(
    [Parameter(Position = 0)]
    [string]$Prompt = "",
    [string]$PromptFile = ""
)

$ErrorActionPreference = "Stop"

$agy = "C:\Users\Rizki Aprita\AppData\Local\agy\bin\agy.exe"
if (-not (Test-Path -LiteralPath $agy)) {
    throw "Antigravity CLI not found at $agy"
}

if ($PromptFile) {
    if (-not (Test-Path -LiteralPath $PromptFile)) {
        throw "Prompt file not found: $PromptFile"
    }
    $Prompt = Get-Content -LiteralPath $PromptFile -Raw
}

if ([string]::IsNullOrWhiteSpace($Prompt)) {
    throw "Provide -Prompt or -PromptFile."
}

# --mode plan keeps the verifier read-only; --dangerously-skip-permissions is
# required because headless print mode cannot answer permission prompts.
& $agy --model gemini-helium --effort xhigh --mode plan --dangerously-skip-permissions --output-format text "--print=$Prompt"
if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
}
