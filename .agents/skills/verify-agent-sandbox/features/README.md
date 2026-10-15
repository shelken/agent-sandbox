# agent-sandbox verification map

This directory is the maintained source for verifying the user-facing behavior of
agent-sandbox. Read the index before driving, then use the matching feature file as the
recipe. Each recipe assumes the workspace [SKILL.md](../SKILL.md) steps for launch, doctor,
and cleanup.

## Baseline preconditions

- Build the wrapper: `nix build .#sb-default --accept-flake-config`.
- Boot the VM with `./result/bin/sb-default up` (idempotent; also runs provision).
- Run the doctor block from SKILL.md and require: VM `running`, `omp --version` printing
  `omp/18.x.x`, `config.yml` readable, and `@ff-labs/fff-bin-linux-arm64-gnu` present.
- Store proofs under `artifacts/verify/`.
- Never drive a VM this run did not create or explicitly adopt.

## Driving conventions

- Treat every command as literal; keep flags and paths unchanged.
- Route non-interactive work through `./result/bin/sb-default exec <cmd>`.
- Route the omp TUI through `.agents/skills/verify-agent-sandbox/scripts/drive-tui.sh`, which
  gives the guest a PTY; plain `exec` never renders the TUI.
- Distinguish expected environment differences from defects: `mp` provider models depend on
  the host magpie forward (`127.0.0.1:3425`), and `fallback chain ... unknown model` warnings
  also appear on the host, so they are not sandbox regressions.

## Proof and skip reporting

- Capture the action and the resulting state, not just the final screen.
- CLI proof includes the command, stdout, and exit code.
- Mount proof includes both the host-side path that was mounted and the in-guest path that
  resolves it.
- Network proof includes the configured rule and the in-guest reachability result.
- Record the feature ID with every artifact.
- Report an unreachable path with the attempted command and the unmet precondition; never
  report a skipped entry point as verified through a different route.

## Feature entry contract

Each feature file starts with an H1 title and one paragraph describing the user-visible
behavior, then uses exactly four H2 sections in this order: `Sub-features`,
`How to get to it (user POV)`, `Driving it with <harness>`, `Gotchas`.

## Features

- [VM lifecycle](./vm-lifecycle.md) covers build, up/down/rm, status, and provision re-run.
- [In-guest omp](./omp-in-guest.md) covers omp availability, config resolution, and TUI start.
- [Host state and config mounts](./mounts.md) covers which host paths reach the guest and which
  stay out.
- [Network policy](./network-policy.md) covers public egress, the precise internal allows, and
  the host-magpie forward.
- [SSH access](./ssh-access.md) covers the native session and the external serve path.
