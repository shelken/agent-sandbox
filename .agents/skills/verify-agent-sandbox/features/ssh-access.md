# SSH access

The guest exposes SSH two ways: the native microsandbox session for a single agent, and a
serve mode that publishes a real SSH server on a host loopback port for external clients such
as scp, rsync, or an editor. There is no sshd inside the guest, and there is no
`ssh-config` subcommand: the host `~/.ssh/config` is a Home Manager read-only symlink
(appending fails with `Permission denied`), so external clients connect directly.

## Sub-features

- `ssh-native` opens a microsandbox-managed session without listening on a port.
- `ssh-serve` publishes the VM as an SSH server on `127.0.0.1:2222`.
- `ssh-direct` connects a stock external client with `ssh -p 2222 root@127.0.0.1`.

## How to get to it (user POV)

- Interactive session: `./result/bin/sb-default ssh`.
- External clients: run `./result/bin/sb-default serve` (its own terminal or backgrounded),
  then `ssh -p 2222 root@127.0.0.1` from any SSH client.

## Driving it with the sb-default CLI

Preconditions:

- `up` completed and the doctor block passes.
- Port `2222` on the host is free for the serve path.

- **Native session.** `./result/bin/sb-default ssh -- uname -a` (or an interactive `ssh`). Returns the guest kernel string; no host port is opened.
- **Serve.** In one terminal run `./result/bin/sb-default serve`. It stays in the foreground and prints `SSH listening 127.0.0.1:2222`.
- **External client.** With serve still running: `ssh -o StrictHostKeyChecking=accept-new -o BatchMode=yes -p 2222 root@127.0.0.1 'whoami; uname -s; ls /workspace >/dev/null && echo workspace-ok'`. Verified output: `root`, `Linux`, `workspace-ok`, exit code `0`.
- **Proof.** Capture the client command's stdout and exit code in `artifacts/verify/ssh-access-client.txt`.

## Gotchas

- `serve` is a foreground command; run it in its own terminal or background it. The client fails unless serve is running.
- The host port is fixed at `2222`. Two sandboxes cannot serve at once.
- Rebuilding the VM (`rm` + `up`) rotates the server host key. A later direct connect fails with `REMOTE HOST IDENTIFICATION HAS CHANGED` until the stale key is cleared: `ssh-keygen -R "[127.0.0.1]:2222"` (verified; accept-new does not cover a changed key).
- Authorizing a new client key is a microsandbox-side action (`msb ssh authorize`); this map does not modify host keys.
