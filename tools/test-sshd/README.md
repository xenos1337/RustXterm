# test-sshd

A small standalone SSH/SFTP server for testing the RustXterm SSH client end to end.
It's built on `russh` 0.66 with the `ring` backend (no NASM needed) and `russh-sftp` 4.
This crate is its own Cargo workspace, so it never affects the main RustXterm build.

## Build and run

```powershell
cd tools\test-sshd
cargo build --release
.\target\release\test-sshd.exe --port 2222 --user test --password test
```

At startup it prints the listen address, the host key `SHA256:` fingerprint, the
host public key (paste it into a `known_hosts` line such as `[127.0.0.1]:2222 ssh-ed25519 AAAA...`),
the auth methods and the SFTP root. Every connection, auth attempt (method, user,
result), channel request, shell command and SFTP operation is logged to stdout.
Stop it with Ctrl-C (Ctrl-Break and SIGTERM also work). A temporary SFTP root is
deleted on shutdown.

## Flags

| Flag | Default | Meaning |
|---|---|---|
| `--port <N>` | `2222` | TCP port |
| `--bind <ADDR>` | `127.0.0.1` | Bind address (`0.0.0.0` for LAN tests) |
| `--user <NAME>` | `test` | Accepted user |
| `--password <PASS>` | `test` | Accepted password |
| `--root <DIR>` | temp dir with sample files | SFTP root (created if missing, but not filled with sample files) |
| `--authorized-key <FILE>` | none | OpenSSH `.pub` file. Turns on `publickey` auth for that key |
| `--kbd-interactive` | off | 2FA: `keyboard-interactive` asks `Password:` and then `Verification code:` (answer `123456`). In this mode a correct `password` login only gives *partial success*, and the client must then answer `Verification code:` through keyboard-interactive |
| `--host-key <FILE>` | ephemeral | Loads the host key from FILE, or creates it there, so the key survives restarts (for known_hosts tests) |
| `--banner <TEXT>` | none | Pre-auth banner text |
| `--host-key-type <T>` | `ed25519` | Type of a generated host key: `ed25519`, `rsa`, `ecdsa`, `dsa` |
| `--kex <LIST>` | all modern | Only offer these key exchanges, e.g. `diffie-hellman-group1-sha1` |
| `--ciphers <LIST>` | all modern | Only offer these ciphers, e.g. `aes128-cbc,3des-cbc` |
| `--macs <LIST>` | all modern | Only offer these MACs, e.g. `hmac-sha1` |
| `--host-key-algs <LIST>` | key default | Only offer these host key signatures, e.g. `ssh-rsa` (SHA-1) |

Combine the last five to emulate old servers and network equipment, e.g.
`--host-key-type rsa --host-key-algs ssh-rsa --kex diffie-hellman-group1-sha1 --ciphers aes128-cbc --macs hmac-sha1`.

The advertised auth methods are `publickey` (if a key is configured),
`keyboard-interactive` (if `--kbd-interactive`) and `password`. All other
methods are rejected. A wrong password does not remove `password` from the
offered methods, so you can retry.

The default sample root contains `hello.txt`, `README.md`, `numbers.txt`
(10,000 lines), `binary.bin` (64 KiB), `big-4MiB.bin`, `unicode-名前.txt`,
`empty-dir/` and `subfolder/nested.txt` plus `subfolder/deeper/deep.txt`.

## Session channel

* **pty-req / window-change / env / x11-req** are accepted and logged. No X11
  display is actually forwarded.
* **shell**: a fake line-based shell with the prompt `test@test-sshd:~$ `. With a pty
  it echoes input and handles Backspace (`0x7f`/`0x08`, including double-width
  characters), Enter (CR, LF or CRLF), Ctrl-C, Ctrl-U, Ctrl-L, and Ctrl-D on an
  empty line. Without a pty it does not echo. A client EOF ends the shell
  (exit status 0).
* **exec**: if the command contains `@@HOST` (the RustXterm remote-monitoring
  loop), the server streams a fake `/proc` snapshot block (`@@HOST` … `@@END`)
  every 2 s, with CPU, memory, network and uptime values that change, until the
  channel is closed. Any other command prints `exec: <command>\n` and exits with
  status 0.
* **subsystem `sftp`**: uses the real filesystem under `--root`. SFTP paths are
  virtual (`/`, `/sub/file`, home = `/`), and `..` can't go above the root.
  Supported operations: realpath, stat/lstat/fstat, opendir/readdir (includes
  `.` and `..`), open/read/write/close, mkdir/rmdir, remove, rename (fails if the
  target exists, as in SFTPv3), and setstat/fsetstat (accepted but ignored).
  Other subsystems are rejected.
* **direct-tcpip** (client `-L` local forwarding): connects to the requested
  `host:port` and pipes data both ways. A failed connect is reported to the
  client as `ConnectFailed`. Remote forwarding (`-R`) and agent forwarding are
  refused.

## Shell commands and what they test

| Command | Tests |
|---|---|
| `help` | List of commands |
| `echo <text>` | Basic output and echo |
| `size` | Prints `COLSxROWS` from pty-req or the latest window-change (resize handling) |
| `colors` | 16 ANSI fg/bg colors, the 256-color palette, truecolor gradients, bold/dim/italic/underline/inverse/strike/blink, box drawing `┌─┐│└┘`, CJK `你好` (double width), emoji, combining marks |
| `seq N` | Prints `1..N` as fast as possible (scrollback and throughput). Ctrl-C interrupts it |
| `alt` | Enters the alternate screen (`ESC[?1049h`), draws a centered box with corner markers, redraws on resize, and returns on any key (`ESC[?1049l`) |
| `mouse` / `mouse drag` / `mouse all` | Turns on mouse reporting (`?1000h` plus `?1006h` SGR, optionally `?1002h` or `?1003h`) and prints each event (button, press/release/scroll, column/row, modifiers). Press `q` to quit |
| `title <text>` | Sets the window title (OSC 0) |
| `bell` | BEL (`0x07`) |
| `env` | Shows `TERM` and the env variables the client sent |
| `clear` | Clears the screen |
| `exit [code]` | Sends exit-status `code`, then EOF and close |
| anything else | `<cmd>: command not found` |

## Quick checks with OpenSSH

```powershell
ssh-keygen -t ed25519 -N '' -f $env:TEMP\tk
.\target\release\test-sshd.exe --authorized-key $env:TEMP\tk.pub
$o = '-p','2222','-i',"$env:TEMP\tk",'-o','BatchMode=yes','-o','StrictHostKeyChecking=no','-o','UserKnownHostsFile=NUL'
ssh @o test@127.0.0.1 "echo hi"                              # exec: echo hi
"echo hello`nsize`nexit 3`n" | ssh -tt @o test@127.0.0.1     # fake shell, exit code 3
sftp -P 2222 -i $env:TEMP\tk -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=NUL -b cmds.txt test@127.0.0.1
ssh @o -N -L 18081:127.0.0.1:8080 test@127.0.0.1             # local forwarding
```

`sftp -b` forces `BatchMode=yes`, which turns off password prompts. For
password logins, either pipe the commands into `sftp` on stdin or use key auth.
