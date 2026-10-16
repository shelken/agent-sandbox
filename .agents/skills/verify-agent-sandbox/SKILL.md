---
name: verify-agent-sandbox
description: Drive and verify the agent-sandbox microsandbox VM (the sb-<machine> CLI in this repo) - VM lifecycle, omp in-guest behavior, host mount/config wiring, network policy, and SSH access. Use whenever you change machines/, packages/wrapper.nix, the flake, or omp/plugin behavior and need to prove the VM actually works end to end.
---

# Verify agent-sandbox

agent-sandbox builds a per-machine wrapper (`sb-<machine>`) that creates and drives one
long-lived microsandbox VM (libkrun, usermode Linux guest). The user-facing surface is the
`sb-<machine>` CLI plus what runs inside that guest: `omp`, the mount layering, and the
network policy. Nothing is a web UI; verification is CLI + PTY + captured files.

This repo has one machine attr (`default`), so the built CLI is `sb-default`.

## Launch

Build the wrapper (darwin-local, seconds; the guest binaries come from the host store):

```bash
nix build .#sb-default --accept-flake-config
```

The `--accept-flake-config` flag is required once so nix trusts this flake's
`nixConfig.extra-substituters` (`cache.numtide.com`, where llm-agents' `omp` closure lives).
Without it, omp is treated as "must build from source" (900+ derivations, needs a Linux
builder) instead of being fetched.

先按 README 创建独占的 disk 类型命名卷，并确认 nix-config 已生成 guest 模型配置，然后启动 VM：

```bash
./result/bin/sb-default up
```

`up` creates the VM if missing and starts it if stopped. It does not install plugins or create forwarding services. Private state lives in the named ext4 volume; host configuration and skills are read-only. See ADR 0005.

Teardown:

```bash
./result/bin/sb-default down   # stop, keep the VM disk
./result/bin/sb-default rm     # stop + destroy the VM
```

`rm` also stops first; calling it on a running VM is fine.

## Doctor

Run this before trusting any result. It is read-only and answers "is this VM worth driving?"

```bash
./result/bin/sb-default status
./result/bin/sb-default exec bash -c 'omp --version && head -2 /root/.omp/agent/config.yml && echo "--- mounts ---" && ls /root/.omp/plugins/node_modules/@ff-labs/ 2>/dev/null'
```

Healthy output: `msb status` shows the VM running with the configured cpus/memory; `omp
--version` prints `omp/18.x.x` (CLI format, slash); `config.yml` prints its first line (proving the nix-config
symlink chain resolves); the `@ff-labs` listing shows a `fff-bin-linux-arm64-gnu` directory
(guest-native, not `darwin`).

If `omp` is not found, `PATH` is missing the entrypoint - use `sb-default exec`, not raw
`msb exec`. If `config.yml` errors, inspect the read-only config mounts. If `@ff-labs` is empty, install or migrate Linux plugins into the guest's private state volume.

## Drive

Prefer the wrapper for anything non-interactive:

```bash
./result/bin/sb-default exec <cmd> ...          # guest bash with the nix tool PATH
./result/bin/sb-default shell                   # interactive shell (allocates a PTY)
```

`omp`'s TUI needs a real terminal, so `exec` (no PTY) is not enough to observe startup -
drive it through the helper, which wraps `msb exec -t` in host-side `script` so the TUI
emits its real startup output:

```bash
.agents/skills/verify-agent-sandbox/scripts/drive-tui.sh [seconds] [guest-workdir]
```

The helper prints the raw TUI stream to stdout. Redirect it to a file to keep it as evidence,
and grep it for the strings a feature file names.

For anything that needs the guest's PATH plus a specific working directory, pass an explicit
`bash -c` through `exec`:

```bash
./result/bin/sb-default exec bash -c 'cd /workspace/active/agent-sandbox && omp models | head'
```

## Evidence

Capture proof under `artifacts/verify/` in this repo (git-ignored scratch; `artifacts/` at the
repo root already holds ad-hoc captures). Name each file `<feature-id>-<what>.txt`.

Proof standards for this app:

- Exercise the real surface: `sb-default` subcommands and in-guest `omp`, never a helper that
  bypasses the wrapper.
- Capture the action and the resulting state: e.g. for a network change, show the rule you
  configured and the guest-side reachability result, not just the edited nix file.
- Verify side effects as well as stdout: read-only config, isolated database/session writes, and guest-native plugin dependencies. Run `bun scripts/verify-omp-isolation.ts` for the state boundary.
- A local `nix build` succeeding is not proof the VM works. Always boot and drive it.
- Exit codes matter: `exec` propagates the guest command's status.

## Cleanup

Tear down only what this run created. Never `pkill`/`kill` by process name.

```bash
./result/bin/sb-default down     # stop the VM this run used
```

Remove guest-side scratch you created (temporary files under `/workspace/...`). Keep the
artifacts you captured - cleanup removes instances and scratch state, never the proof.
If you created extra probe sandboxes with raw `msb create`, remove each by name:
`msb stop <name>; msb rm <name>`.

## Helpers

- `scripts/drive-tui.sh` - drives the omp TUI over a real PTY and prints the raw stream.
  Usage: `scripts/drive-tui.sh [seconds] [guest-workdir]` (defaults: 60 seconds, `/workspace/active/agent-sandbox`).
  It does not tear anything down; run `sb-default down` yourself when finished.

## Feature map

See [features/README.md](./features/README.md) for the maintained list of user-facing
features and their recipes.
