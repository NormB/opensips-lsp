# opensips-lsp one-command installer for Windows (PowerShell).
#
#   irm https://raw.githubusercontent.com/NormB/opensips-lsp/main/install.ps1 | iex
#
# Downloads the latest release for this machine, installs the server
# to %LOCALAPPDATA%\opensips-lsp, and installs the VS Code extension
# into every editor CLI found (code, code-insiders, codium). The
# extension carries its own copy of the server.
$ErrorActionPreference = 'Stop'

$repo = 'NormB/opensips-lsp'
$arch, $target = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'aarch64', 'win32-arm64' } else { 'x86_64', 'win32-x64' }
$tag = (Invoke-RestMethod "https://api.github.com/repos/$repo/releases/latest").tag_name
Write-Host "Installing opensips-lsp $tag for $arch ..."

$dest = Join-Path $env:LOCALAPPDATA 'opensips-lsp'
New-Item -ItemType Directory -Force -Path $dest | Out-Null
$zip = Join-Path $env:TEMP 'opensips-lsp.zip'
Invoke-WebRequest "https://github.com/$repo/releases/download/$tag/opensips-lsp-$tag-$arch-windows.zip" -OutFile $zip
Expand-Archive -Path $zip -DestinationPath $dest -Force
Remove-Item $zip
Write-Host "Server installed: $dest\opensips-lsp.exe"
Write-Host "NOTE: the VS Code extension carries its own server and does not need"
Write-Host "      this one. Add $dest to your PATH for other editors and for"
Write-Host "      'opensips-lsp check' in a terminal."

$vsixUrl = "https://github.com/$repo/releases/download/$tag/opensips-lsp-ext-$tag-$target.vsix"
$editors = @('code', 'code-insiders', 'codium' | Where-Object { Get-Command $_ -ErrorAction SilentlyContinue })
$installed = $editors.Count -gt 0
if ($installed) {
    $vsix = Join-Path $env:TEMP "opensips-lsp-ext-$tag-$target.vsix"
    try {
        Invoke-WebRequest $vsixUrl -OutFile $vsix
        foreach ($editor in $editors) {
            & $editor --install-extension $vsix --force | Out-Null
            Write-Host "Extension installed into $editor."
        }
    } finally {
        Remove-Item $vsix -ErrorAction SilentlyContinue
    }
}
if ($installed) {
    Write-Host ""
    Write-Host "NOTE: installing from a file means your editor will NOT offer"
    Write-Host "      updates for this extension - a sideloaded VSIX carries no"
    Write-Host "      marketplace metadata. To get updates, either re-run this"
    Write-Host "      script, or install it from the Extensions view instead."
}
if (-not $installed) {
    Write-Host "No editor CLI found. Install the extension by hand:"
    Write-Host "  1. Download: $vsixUrl"
    Write-Host "  2. In VS Code press Ctrl+Shift+X, click the '...' menu,"
    Write-Host "     choose 'Install from VSIX...' and pick the file."
}
