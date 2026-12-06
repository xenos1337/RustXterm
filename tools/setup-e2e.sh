#!/bin/sh
# One-time setup for the end-to-end tests (`cargo test e2e -- --ignored`) on
# macOS and Linux; tools/setup-e2e.ps1 does the same on Windows.
#
# Builds tools/test-sshd (the SSH/SFTP test server) and creates tools/.venv with
# the Python packages the FTP/FTPS/S3 tests use (tools/e2e-requirements.txt).
# The tests find tools/.venv on their own. Re-run it any time; it only adds what
# is missing.
set -eu
tools=$(cd "$(dirname "$0")" && pwd)
venv="$tools/.venv"

echo 'Building tools/test-sshd ...'
cargo build --release --manifest-path "$tools/test-sshd/Cargo.toml"

requirements="$tools/e2e-requirements.txt"
if command -v uv >/dev/null 2>&1; then
    # uv brings its own venv and pip (no python3-venv package needed).
    [ -x "$venv/bin/python" ] || uv venv --quiet "$venv"
    VIRTUAL_ENV="$venv" uv pip install --quiet -r "$requirements"
else
    if [ ! -x "$venv/bin/python" ]; then
        echo "Creating $venv ..."
        if ! python3 -m venv "$venv"; then
            rm -rf "$venv"
            echo 'Could not create a Python virtual environment (Debian/Ubuntu: apt install python3-venv).' >&2
            echo 'The SSH/SFTP tests are ready; the FTP/FTPS/S3 tests will be skipped.' >&2
            exit 0
        fi
    fi
    "$venv/bin/python" -m pip install --quiet --disable-pip-version-check -r "$requirements"
fi
echo 'Ready: cargo test e2e -- --ignored'
