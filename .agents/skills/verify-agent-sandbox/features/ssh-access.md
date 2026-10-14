# SSH access

The guest exposes SSH two ways: the native microsandbox session for a single agent, and a
serve mode that publishes a real SSH server on a host loopback port for external clients such
as scp, rsync, or an editor. There is no sshd inside the guest.

## Sub-features

- `ssh-native` opens a microsandbox-managed session without listening on a port.
- `ssh-serve` publishes the VM as an SSH server on `127.0.0.1:2222`.
- `ssh-config` writes an idempotent `~/.ssh/config` entry for that server.

## How to get to it (user POV)

- Interactive session: `./result/bin/sb-default ssh`.
- External clients: `./result/bin/sb-default serve` in one terminal, then
  `./result/bin/sb-default ssh-config`, then `ssh sb-default`.

## Driving it with the sb-default CLI

Preconditions:

- `up` completed and the doctor block passes.
- Port `2222` on the host is free for the serve path.

- **Native session.** `./result/bin/sb-default ssh -- uname -a` (or an interactive `ssh`). Returns the guest kernel string; no host port is opened.
- **Serve.** In one terminal run `./result/bin/sb-default serve`. It stays in the foreground and the VM becomes reachable at `127.0.0.1:2222`.
- **Config entry.** `./result/bin/sb-default ssh-config`. Prints `Added Host sb-default to ~/.ssh/config` the first time; running it again prints the already-present message. `grep -c "Host sb-default" ~/.ssh/config` returns `1`.
- **External client.** With serve still running, `ssh -o StrictHostKeyChecking=accept-new sb-default uname -a`. Returns the guest kernel string, proving a stock SSH client can reach the VM.
- **Proof.** Capture the serve process output and the client result:
  `./result/bin/sb-default ssh-config 2>&1 | tee artifacts/verify/ssh-access-config.txt` and the client command's stdout in `artifacts/verify/ssh-access-client.txt`.

## Gotchas

- `serve` is a foreground command; run it in its own terminal or background it. `ssh-config` only writes the entry - the client fails unless serve is running.
- The host port is fixed at `2222`. Two sandboxes cannot serve at once.
- `ssh-config` is idempotent by design; a second run reports the existing entry rather than adding a duplicate.
- Authorizing a new client key is a microsandbox-side action (`msb ssh authorize`); this map does not modify host keys.
