# Network policy

Network policy decides what the guest can reach. This feature covers the three shapes that
matter here: ordinary public egress keeps working, exactly two internal LLM endpoints are
allowed, and the host magpie service is reachable through a forwarded guest loopback port.

## Sub-features

- `net-public` keeps public DNS and egress working under the `public` profile.
- `net-internal` allows only the named internal LLM addresses via `--net-rule`.
- `net-magpie` forwards guest `127.0.0.1:3425` to the host magpie so `mp` provider models exist.

## How to get to it (user POV)

- Inspect the policy: read the `networkProfiles`/`netRules` fields in `machines/default.nix`.
- From the guest: `./result/bin/sb-default exec <cmd>` to probe reachability.

## Driving it with the sb-default CLI

Preconditions:

- `up` completed after the current `machines/default.nix`, and provision ran (it starts the forward).

- **Public DNS and egress.** `./result/bin/sb-default exec bash -c 'getent hosts api.github.com; curl -s -o /dev/null -w "github %{http_code}\n" --max-time 8 https://api.github.com'`. Resolves a name and returns `github 200`.
- **Internal DNS resolves.** `./result/bin/sb-default exec bash -c 'getent hosts commandcode.int.ooooo.space'`. Resolves to the internal address (`192.168.69.46`), which requires that address to be allowed, because rebind protection rejects private answers otherwise.
- **Internal endpoint reachable.** `./result/bin/sb-default exec bash -c 'curl -s -o /dev/null -w "%{http_code}\n" --max-time 10 https://commandcode.int.ooooo.space/v1/models'`. Returns `200`.
- **Second internal address reachable.** `./result/bin/sb-default exec bash -c 'curl -s -o /dev/null -w "%{http_code}\n" --max-time 10 http://192.168.69.60:8317/v1/models'`. Returns `401` (reachable, auth required) - the proof is that it is not a timeout.
- **Magpie forward up.** `./result/bin/sb-default exec bash -c 'pgrep -f "TCP-LISTEN:3425" >/dev/null && echo forward-running; curl -s -o /dev/null -w "magpie %{http_code}\n" --max-time 10 http://127.0.0.1:3425/v1/models'`. Prints `forward-running` and `magpie 200`.
- **Host-backed models appear.** `./result/bin/sb-default exec bash -c 'omp models | grep -E "^mp \("'`. Lists `mp (50)`; without the forward this line is absent.
- **Proof.** `./result/bin/sb-default exec bash -c 'curl -s -o /dev/null -w "%{http_code}\n" --max-time 10 https://commandcode.int.ooooo.space/v1/models; pgrep -f TCP-LISTEN:3425; curl -s -o /dev/null -w "%{http_code}\n" --max-time 10 http://127.0.0.1:3425/v1/models' 2>&1 | tee artifacts/verify/network-policy.txt`.

## Gotchas

- Do not express the internal allow list as a YAML `allow:` array. A non-empty `allow` switches egress to deny-by-default and public DNS stops resolving. Use `--net-rule` instead, which the wrapper passes from `netRules`.
- `public` blocks private destinations, and rebind protection rejects a domain that resolves to a private address unless that resolved address is allowed. Allow the addressed IP, not only the name.
- Guest `127.0.0.1` is the guest, never the host. Host services need the `host` profile plus `host.microsandbox.internal`, which is why magpie needs the socat forward.
- The forward lives only for the current boot; `down` then `up` re-runs provision and restores it.
- A `401` from the internal model endpoint is success for reachability. Only a timeout or connection error is a failure.
