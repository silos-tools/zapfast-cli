# Installs the latest zapfast-cli release for the current user. The repository
# is private, so this needs the GitHub CLI, logged in with `gh auth login`.
$ErrorActionPreference = 'Stop'
$repository = 'silosreid/zapfast-cli'
$target = Join-Path $env:LOCALAPPDATA 'Programs\zapfast-cli'
$staging = Join-Path ([IO.Path]::GetTempPath()) ([IO.Path]::GetRandomFileName())
New-Item -ItemType Directory $staging | Out-Null
try {
    gh release download --repo $repository --dir $staging --pattern zapfast-cli.exe --pattern SHA256SUMS
    if ($LASTEXITCODE -ne 0) { throw 'gh could not download the release' }
    $expected = ((Get-Content "$staging\SHA256SUMS") -match 'zapfast-cli\.exe$')[0] -split '\s+' | Select-Object -First 1
    $actual = (Get-FileHash "$staging\zapfast-cli.exe" -Algorithm SHA256).Hash
    if ($actual -ne $expected) { throw 'The download does not match its checksum; nothing was installed' }

    New-Item -ItemType Directory -Force $target | Out-Null
    Copy-Item "$staging\zapfast-cli.exe" "$target\zapfast-cli.exe" -Force
    # A release has OpenSSL built in; a hand-built copy left this beside it.
    Remove-Item "$target\libcrypto-*.dll" -ErrorAction SilentlyContinue

    $key = Get-Item HKCU:\Environment
    $path = $key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
    if (($path -split ';') -notcontains $target) {
        $kind = if ($path) { $key.GetValueKind('Path') } else { 'ExpandString' }
        Set-ItemProperty HKCU:\Environment -Name Path -Value (($path.TrimEnd(';') + ';' + $target).TrimStart(';')) -Type $kind
        Write-Host 'Added to PATH. Open a new terminal.'
    }
    & "$target\zapfast-cli.exe" --version
} finally {
    Remove-Item $staging -Recurse -Force
}
