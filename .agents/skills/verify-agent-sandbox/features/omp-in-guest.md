# In-guest omp

`omp` runs inside the VM as a plain Linux process, launched through the wrapper's entrypoint so
it sees the guest's tool PATH. This feature covers finding omp, resolving the user's real
config, listing providers/models, and starting the TUI without the native-library failure that
a host-platform plugin install used to cause.

## Sub-features

- `omp-path` makes `omp` resolvable through the entrypoint PATH.
- `omp-config` resolves the Home Manager config symlink chain to real values.
- `omp-models` discovers provider model lists, including the host-backed `mp` provider.
- `omp-tui` starts the interactive TUI with a PTY and no native-library init failure.

## How to get to it (user POV)

- Any guest command: `./result/bin/sb-default exec <cmd>`.
- Interactive shell: `./result/bin/sb-default shell`.
- The TUI: `drive-tui.sh`, which allocates a PTY.

## Driving it with the sb-default CLI

Preconditions:

- Doctor block from SKILL.md passes.
- `up` has completed with the private state volume; required plugins have been installed or migrated inside that volume.

- **Resolve omp.** `./result/bin/sb-default exec which omp`. Prints a `/nix/store/...-omp-<version>/bin/omp` path. A bare `msb exec` would not find it, because only the entrypoint sets the guest PATH.
- **Version.** `./result/bin/sb-default exec omp --version`. Prints a version (`omp/18.x.x`; the TUI banner shows `v18.x.x`).
- **Config resolves.** `./result/bin/sb-default exec bash -c 'test -r /root/.omp/agent/config.yml && test -r /root/.omp/agent/models.yml'`. Both read-only configs are readable; models use the generated guest configuration.
- **Provider discovery.** `./result/bin/sb-default exec omp models mp --json`. Reports the models served by the host through microsandbox's native host network; no proxy or guest-side service is required.
- **TUI starts clean.** `.agents/skills/verify-agent-sandbox/scripts/drive-tui.sh > artifacts/verify/omp-in-guest-tui.txt 2>&1`. The captured stream contains the version banner and no `FFF init failed: fff native library not found` line. Grep proof: `grep -c "FFF init failed" artifacts/verify/omp-in-guest-tui.txt` returns `0`.
- **Guest-native plugin binary.** `./result/bin/sb-default exec bash -c 'ls /root/.omp/plugins/node_modules/@ff-labs/'`. Shows `fff-bin-linux-arm64-gnu` (Linux) and no `fff-bin-darwin-arm64`.
- **Proof.** Keep `artifacts/verify/omp-in-guest-tui.txt` together with the `omp models` output.

## Gotchas

- `drive-tui.sh` ends with exit code `124` because `timeout` kills the TUI; that is expected and is not a failure.
- Without a PTY the TUI does not render at all, so a plain `exec omp` proves nothing about startup-time plugin errors.
- The guest must never see host plugin binaries. If `@ff-labs/fff-bin-darwin-arm64` appears in the guest, a host `plugins` path was mounted instead of installed guest-side.
- `fallback chain ... references unknown model` warnings also occur on the host, so they are a config matter, not a sandbox regression. Do not chase them from the guest.
