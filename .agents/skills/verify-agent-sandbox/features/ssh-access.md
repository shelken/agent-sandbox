# SSH access

The guest exposes SSH two ways: the native microsandbox session and a serve mode that publishes a real SSH server on a host loopback port for external clients. There is no sshd inside the guest. Both `sb ssh` and `serve` use the guest's native `/bin/sh` and do not load the nix tools entrypoint. For agent work use `sb exec` or `sb shell`.

## Sub-features

- `ssh-native` opens a microsandbox-managed session without listening on a port.
- `ssh-serve` publishes the VM as an SSH server on `127.0.0.1:2222`.
- `ssh-direct` connects a stock external client with `ssh -p 2222 root@127.0.0.1`.

## How to get to it (user POV)

- Interactive session: `./result/bin/sb-default ssh`.
- External clients: run `./result/bin/sb-default serve` (its own terminal or backgrounded), then `ssh -p 2222 root@127.0.0.1`.

## Driving it with the sb-default CLI

Preconditions:

- `up` completed and the doctor block passes.
- Port `2222` on the host is free for the serve path.

- **Native session.** `./result/bin/sb-default ssh -- uname -a`. Returns the guest kernel string. Non-interactive commands run via sh, not bash.
- **Serve.** In one terminal run `./result/bin/sb-default serve`. It stays foreground.
- **External client.** With serve still running: `ssh -o StrictHostKeyChecking=accept-new -o BatchMode=yes -p 2222 root@127.0.0.1 'whoami; uname -s; ls /workspace >/dev/null && echo workspace-ok'`. Verified output: `root`, `Linux`, `workspace-ok`, exit 0.
- **Proof.** Capture client stdout and exit code in `artifacts/verify/ssh-access-client.txt`.

## Gotchas

- `sb ssh` sessions have no nix tools PATH (no omp, rg, etc). Use `sb shell` or `sb exec` for agent work.
- `serve` is foreground. Run in its own terminal or background it. The client fails unless serve is running.
- Port `2222` is fixed. Two sandboxes cannot serve at once.
- Rebuilding the VM (`rm` + `up`) rotates the server host key. A later connect fails with `REMOTE HOST IDENTIFICATION HAS CHANGED` until cleared: `ssh-keygen -R "[127.0.0.1]:2222"`.
- Authorizing a new client key is `msb ssh authorize`.
