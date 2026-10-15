# Host state and config mounts

Mounts decide what the guest shares with the host. This feature covers the two things mounts
must get right at once: the agent's state and config must be the host's real files, and no
host-platform binary may enter the guest.

## Sub-features

- `mount-state` shares the whole omp agent state directory with the host.
- `mount-config` makes the nix-config-managed config readable in the guest.
- `mount-skills` exposes the shared skills tree.
- `mount-store` exposes the host nix store read-only so tools and symlink targets resolve.
- `mount-isolation` keeps host plugin/native directories out of the guest.

## How to get to it (user POV)

- Inspect the effective mounts: read `machines/default.nix`, then `./result/bin/sb-default exec`.
- The guest sees host paths under `/workspace` (host `~/Code`), `/root/.omp/agent`, `/root/.agents`,
  and `/nix/store`, plus `~/nix-config` at the same absolute path as the host.

## Driving it with the sb-default CLI

Preconditions:

- `up` completed after the current `machines/default.nix`.

- **State is shared.** `./result/bin/sb-default exec bash -c 'ls -la /root/.omp/agent/agent.db'`. The file exists and is the host's `~/.omp/agent/agent.db`.
- **Whole directory, one mount line.** `./result/bin/sb-default exec bash -c 'ls /root/.omp/agent | wc -l'`. Matches the host listing; new state files (databases, sessions, blobs) appear without editing the mount list.
- **Config resolves.** `./result/bin/sb-default exec bash -c 'head -2 /root/.omp/agent/config.yml'`. Prints real YAML, proving the store symlink plus `~/nix-config` mount resolve the chain.
- **Skills present.** `./result/bin/sb-default exec bash -c 'ls /root/.agents/skills | wc -l'`. Reports the shared skills count (three digits, matching the host).
- **Store is read-only.** `./result/bin/sb-default exec bash -c 'touch /nix/store/should-fail'`. Fails with `Read-only file system`.
- **Host platform binaries are absent.** `./result/bin/sb-default exec bash -c 'ls /root/.omp/plugins/node_modules/@ff-labs/'`. Shows only guest-installed `fff-bin-linux-arm64-gnu`, never a `*-darwin-*` entry; `/root/.omp/natives` does not exist.
- **Workspace projects.** `./result/bin/sb-default exec bash -c 'ls /workspace'`. Lists the host `~/Code` entries.
- **Proof.** `./result/bin/sb-default exec bash -c 'head -2 /root/.omp/agent/config.yml; ls /root/.agents/skills | wc -l; touch /nix/store/x 2>&1' 2>&1 | tee artifacts/verify/mounts-host-state.txt`.

## Gotchas

- The single `~/.omp/agent` directory mount is safe only because that directory was scanned and contains zero platform binaries (9000+ files, 0 Mach-O). The darwin binaries live one level up in `~/.omp/plugins` and `~/.omp/natives`, which are not mounted. Re-scan before relaxing anything further: `find ~/.omp/agent -type f -print0 | xargs -0 file | grep -c Mach-O`.
- Home Manager config files are symlinks; msb refuses to mount a symlink and also refuses root-owned store targets without `stat-virt=relaxed`. Both options are needed.
- Changing `mounts` needs `rm` then `up`; `up` alone reuses the previous conf.
- The agent directory mount also exposes its `cache/` and `logs/` over virtiofs. Harmless, but it is shared traffic, not VM-local disk.
- `agent.db` symlink targets must exist in the guest, so the store mount and the `~/nix-config` mount are both required, neither alone is enough.
