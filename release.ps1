# Builds target\dist\release\leaf.exe for publishing. It needs no Visual C++
# runtime and holds no local folder names, which would reveal the Windows user.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$cargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$HOME\.cargo" }
$rustup = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { "$HOME\.rustup" }
# Separated by 0x1f because the folder names may contain spaces.
$env:CARGO_ENCODED_RUSTFLAGS = @(
    '-Ctarget-feature=+crt-static'
    "--remap-path-prefix=$cargo=cargo"
    "--remap-path-prefix=$rustup=rustup"
    "--remap-path-prefix=$PSScriptRoot=leaf"
) -join [char]0x1f
# A relative target folder is joined with "/", which the prefix would miss.
$env:CARGO_TARGET_DIR = "$PSScriptRoot\target\dist"
cargo build --release --locked
if ($LASTEXITCODE) { exit $LASTEXITCODE }
$exe = "$PSScriptRoot\target\dist\release\leaf.exe"
$text = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($exe))
if ($text.IndexOf("\Users\$env:USERNAME", [StringComparison]::OrdinalIgnoreCase) -ge 0) {
    throw 'The executable still contains a local folder name'
}
Get-FileHash $exe -Algorithm SHA256 | Format-List
