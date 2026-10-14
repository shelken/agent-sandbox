# Host state and config mounts

Mounts decide what the guest shares with the host. This feature covers the two things mounts
must get right at once: the agent's state and config must be the host's real files, and no
host-platform binary may enter the guest.

## Sub-features

- `mount-state` shares omp state (databases, sessions, memories, blobs, auth) with the host.
- `mount-config` makes the nix-config-managed config readable in the guest.
- `mount-skills` exposes the shared skills tree.
- `mount-store` exposes the host nix store read-only so tools and symlink targets resolve.
- `mount-isolation` keeps host plugin/native directories out of the guest.

## How to get to it (user POV)

- Inspect the effective mounts: read `machines/default.nix`, then `./result/bin/sb-default exec`.
- The guest sees host paths under `/workspace` (host `~/Code`), `/root/.omp`, `/root/.agents`,
  and `/nix/store`, plus `~/nix-config` at the same absolute path as the host.

## Driving it with the sb-default CLI

Preconditions:

- `up` completed after the current `machines/default.nix`.

- **State is shared.** `./result/bin/sb-default exec bash -c 'ls -la /root/.omp/agent/agent.db'`. The file exists and matches the host's `~/.omp/agent/agent.db` identity.
- **Config resolves.** `./result/bin/sb-default exec bash -c 'head -2 /root/.omp/agent/config.yml'`. Prints real YAML, proving the store symlink plus `~/nix-config` mount resolve the chain.
- **Skills present.** `./result/bin/sb-default exec bash -c 'ls /root/.agents/skills | wc -l'`. Reports the shared skills count (three digits, matching the host).
- **Store is read-only.** `./result/bin/sb-default exec bash -c 'touch /nix/store/should-fail'`. Fails with `Read-only file system`.
- **Host platform binaries are absent.** `./result/bin/sb-default exec bash -c 'ls /root/.omp/plugins 2>&1; ls /root/.omp/natives 2>&1'`. Neither host directory is mounted wholesale; only guest-installed content exists under `/root/.omp/plugins`.
- **Workspace projects.** `./result/bin/sb-default exec bash -c 'ls /workspace'`. Lists the host `~/Code` entries.
- **Proof.** `./result/bin/sb-default exec bash -c 'head -2 /root/.omp/agent/config.yml; ls /root/.agents/skills | wc -l; touch /nix/store/x 2>&1' 2>&1 | tee artifacts/verify/mounts-host-state.txt`.

## Gotchas

- A wholesale `~/.omp` mount reintroduces host `plugins/` and `natives/` (darwin binaries) into a Linux guest and breaks native modules. Mount state and config item by item.
- Home Manager config files are symlinks; msb refuses to mount a symlink and also refuses root-owned store targets without `stat-virt=relaxed`. Both options are needed on those entries.
- Changing `mounts` needs `rm` then `up`; `up` alone reuses the previous conf.
- `agent.db` symlink targets must exist in the guest, so the store mount and the `~/nix-config` mount are both required - neither alone is enough.
