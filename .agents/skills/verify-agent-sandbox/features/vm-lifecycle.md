# VM lifecycle

The `sb-default` CLI owns one long-lived microsandbox VM per machine: it builds the wrapper
from the flake, creates or starts the VM, reruns guest provisioning, reports status, and
destroys the VM. Everything else in this map runs on top of a VM this lifecycle produced.

## Sub-features

- `vm-build` builds the `sb-default` wrapper from the flake with the numtide substituter trusted.
- `vm-up` creates the VM if absent, starts it if stopped, and always runs provision.
- `vm-status` reports the VM state, cpus, and memory.
- `vm-down` stops the VM while keeping its disk.
- `vm-rm` stops and destroys the VM.
- `vm-provision` prepares guest-only state: omp plugins and the host magpie forward.

## How to get to it (user POV)

- Build: `nix build .#sb-default --accept-flake-config`.
- Start: `./result/bin/sb-default up`.
- Inspect: `./result/bin/sb-default status`.
- Stop: `./result/bin/sb-default down`.
- Destroy: `./result/bin/sb-default rm`.
- Ask for help: `./result/bin/sb-default` with no arguments.

## Driving it with the sb-default CLI

Preconditions:

- Repo root is the working directory.
- No other run is driving `sb-default`.

- **Build.** `nix build .#sb-default --accept-flake-config`. Exit code `0` and `result/bin/sb-default` exists.
- **Boot.** `./result/bin/sb-default up`. Prints either `sb-default created and booted.` or `sb-default already exists (started if it was stopped).`, then `Running provision...`. Exit code `0`.
- **Provision took effect.** `./result/bin/sb-default exec bash -c 'ls /root/.omp/plugins/node_modules/@ff-labs/ | head -3'`. Lists `fff-bin-linux-arm64-gnu` (guest-native platform package).
- **Idempotent up.** `./result/bin/sb-default up` immediately again. Prints the already-exists branch and reruns provision without recreating the VM; `status` still shows one `sb-default`.
- **Status.** `./result/bin/sb-default status`. Table shows `sb-default`, `ubuntu`, the configured cpus (`4 / 4`) and memory (`8 GiB / 8 GiB`), status `running`.
- **Stop.** `./result/bin/sb-default down`, then `./result/bin/sb-default status`. The VM reports a stopped state and `up` brings it back without a rebuild.
- **Destroy.** `./result/bin/sb-default rm`. Prints `Removed sb-default`; a following `msb list` no longer lists it. Guest-only state installed by provision is gone until the next `up`.
- **Proof.** `./result/bin/sb-default up 2>&1 | tee artifacts/verify/vm-lifecycle-up.txt` and `./result/bin/sb-default status 2>&1 | tee artifacts/verify/vm-lifecycle-status.txt`. The artifacts show the boot message, the provision run, and the running status line.

## Gotchas

- Without `--accept-flake-config`, omp and its dependencies are treated as needing a source build (hundreds of derivations) instead of being fetched from `cache.numtide.com`; the build appears to hang or fails without a Linux builder.
- `up` on an existing VM never re-reads the conf file. Mount, network, and resource changes require `rm` then `up`; only provision text is re-run in place.
- `rm` on a running VM is expected to work (the wrapper stops first). A raw `msb rm` is not, and fails with "sandbox is running".
- Provision installs guest-only state on the VM disk. That state does not survive `rm`, so treat the first `up` after a destroy as the slow path.
