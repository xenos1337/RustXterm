<#
.SYNOPSIS
    One-time setup for the end-to-end tests (`cargo test e2e -- --ignored`).

.DESCRIPTION
    Builds tools/test-sshd (the SSH/SFTP test server) and creates tools/.venv with the
    Python packages the FTP/FTPS/S3 tests use (tools/e2e-requirements.txt). The tests
    find tools/.venv on their own. Re-run it any time; it only adds what is missing.
#>
$ErrorActionPreference = 'Stop'
$tools = $PSScriptRoot
$venv = Join-Path $tools '.venv'

Write-Host 'Building tools/test-sshd ...'
cargo build --release --manifest-path (Join-Path $tools 'test-sshd\Cargo.toml')
if ($LASTEXITCODE -ne 0) { throw 'building test-sshd failed' }

if (-not (Test-Path (Join-Path $venv 'Scripts\python.exe'))) {
    $python = if (Get-Command py -ErrorAction SilentlyContinue) { @('py', '-3') } else { @('python') }
    Write-Host "Creating $venv ..."
    & $python[0] @($python | Select-Object -Skip 1) -m venv $venv
    if ($LASTEXITCODE -ne 0) { throw 'creating the virtual environment failed (is Python 3 installed?)' }
}
$py = Join-Path $venv 'Scripts\python.exe'
& $py -m pip install --quiet --disable-pip-version-check -r (Join-Path $tools 'e2e-requirements.txt')
if ($LASTEXITCODE -ne 0) { throw 'installing the Python packages failed' }
Write-Host 'Ready: cargo test e2e -- --ignored'
