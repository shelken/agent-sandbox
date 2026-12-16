from __future__ import annotations

import json
import os
from dataclasses import dataclass
from functools import cached_property
from typing import Mapping

from .ceiling import Ceiling
from .errors import SbError

VM_NAME = "sb-main"
RUNTIME_MOUNT = "/opt/sb/runtime"


@dataclass(frozen=True)
class Config:
    msb_home: str
    policy_yaml: str
    publish_dir: str
    launcher: str
    guest_status: str
    sync_lock: str
    guest_sync: str | None
    runtime_dir: str | None
    guest_config_mount: str
    guest_contexts_dir: str
    guest_data_dir: str
    mise_host_dir: str
    mise_guest_mount: str
    mise_url_replacements_file: str
    npm_rc_file: str
    host_credentials: bool
    host_secret_files: Mapping[str, str]
    snapshot_cmd: tuple[str, ...]
    delegate_default_node: str
    delegate_nodes: tuple[str, ...]
    delegate_root_dir: str
    home: str
    msb_env: Mapping[str, str]

    @property
    def approval_dir(self) -> str:
        return os.path.join(self.msb_home, "approvals")

    @property
    def lock_dir(self) -> str:
        return os.path.join(self.msb_home, "locks")

    @cached_property
    def ceiling(self) -> Ceiling:
        return Ceiling.load(self.policy_yaml, self.home, use_defaults=not self.msb_env.get("SB_CONFIG_FILE"))

    @staticmethod
    def load(env: Mapping[str, str] = os.environ) -> "Config":
        path = env.get("SB_CONFIG_FILE")
        home = env.get("HOME", "")
        if path:
            with open(path, encoding="utf-8") as f:
                nix = json.load(f)
        else:
            if not os.path.isabs(home):
                raise SbError("请将 HOME 设置为用户主目录的绝对路径")
            config = env.get("XDG_CONFIG_HOME") or os.path.join(home, ".config")
            data = env.get("XDG_DATA_HOME") or os.path.join(home, ".local", "share")
            msb_home = env.get("MSB_HOME") or os.path.join(data, "sb")
            nix = {
                "runtime": "standalone",
                "policy_yaml": os.path.join(config, "sb", "config.yaml"),
                "msb_home": msb_home,
                "msb_config": os.path.join(msb_home, "microsandbox.json"),
            }
        msb_config = env.get("MSB_CONFIG_PATH") or nix.get("msb_config")
        msb_home = env.get("MSB_HOME") or nix.get("msb_home")
        if not msb_home or not msb_config:
            raise SbError("请在 sb 配置中指定 msb_home 和 msb_config，或设置 MSB_HOME 和 MSB_CONFIG_PATH")
        runtime_dir = None
        if nix.get("runtime") == "standalone":
            runtime_dir = os.path.realpath(os.path.join(msb_home, "runtime"))
            nix.update(
                launcher=f"{RUNTIME_MOUNT}/standalone.sh",
                guest_status=f"{RUNTIME_MOUNT}/guest-status.sh",
                guest_sync=None,
                guest={"config_mount": "", "contexts_dir": "/run/sb/contexts", "data_dir": "/var/lib/sb"},
                publish_dir="",
                sync_lock="",
                mise={"host_dir": "", "guest_mount": "", "url_replacements_file": ""},
                host_credentials=False,
                host_secret_files={},
                snapshot_cmd=[],
            )
        guest = nix["guest"]
        delegate = nix.get("delegate") or {}
        return Config(
            msb_home=msb_home,
            runtime_dir=runtime_dir,
            policy_yaml=nix["policy_yaml"],
            publish_dir=nix["publish_dir"],
            launcher=nix["launcher"],
            guest_status=nix["guest_status"],
            sync_lock=nix["sync_lock"],
            guest_sync=nix["guest_sync"],
            guest_config_mount=guest["config_mount"],
            guest_contexts_dir=guest["contexts_dir"],
            guest_data_dir=guest["data_dir"],
            mise_host_dir=nix["mise"]["host_dir"],
            mise_guest_mount=nix["mise"]["guest_mount"],
            mise_url_replacements_file=nix["mise"]["url_replacements_file"],
            npm_rc_file=nix.get("npm_rc_file", ""),
            host_credentials=nix["host_credentials"],
            host_secret_files=nix["host_secret_files"],
            snapshot_cmd=tuple(nix["snapshot_cmd"]),
            delegate_default_node=delegate.get("default_node") or "local",
            delegate_nodes=tuple(delegate.get("nodes", ())),
            delegate_root_dir=delegate.get("root_dir") or os.path.join(home, "Code", ".delegate"),
            home=home,
            msb_env={**env, "MSB_HOME": msb_home, "MSB_CONFIG_PATH": msb_config},
        )
