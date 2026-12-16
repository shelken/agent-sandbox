from __future__ import annotations

import json
import os
from dataclasses import dataclass
from functools import cached_property
from typing import Any, Mapping

from .ceiling import Ceiling, expand_path, standalone_policy
from .errors import SbError
from .yamlio import load_mapping, mapping, required

VM_NAME = "sb-main"
RUNTIME_MOUNT = "/opt/sb/runtime"


@dataclass(frozen=True)
class Config:
    msb_home: str
    policy_yaml: str
    standalone: dict[str, Any] | None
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
        if self.standalone is not None:
            return Ceiling.parse(self.standalone, self.home)
        if not os.path.isfile(self.policy_yaml):
            raise SbError(f"找不到全局能力上限配置文件: {self.policy_yaml}")
        return Ceiling.parse(load_mapping(self.policy_yaml), self.home)

    @staticmethod
    def load(env: Mapping[str, str] = os.environ) -> "Config":
        path = env.get("SB_CONFIG_FILE")
        home = env.get("HOME", "")
        standalone = None
        if path:
            with open(path, encoding="utf-8") as f:
                nix = json.load(f)
            msb_config = env.get("MSB_CONFIG_PATH") or nix.get("msb_config")
            msb_home = env.get("MSB_HOME") or nix.get("msb_home")
        else:
            if not os.path.isabs(home):
                raise SbError("请将 HOME 设置为用户主目录的绝对路径")
            config = env.get("XDG_CONFIG_HOME") or os.path.join(home, ".config")
            data = env.get("XDG_DATA_HOME") or os.path.join(home, ".local", "share")
            if not os.path.isabs(config) or not os.path.isabs(data):
                raise SbError("XDG_CONFIG_HOME 和 XDG_DATA_HOME 必须是绝对路径")
            # Nix 登录环境的 MSB_* 指向另一个同名 VM，独立入口不能重建它。
            msb_home = os.path.join(data, "sb")
            msb_config = os.path.join(msb_home, "microsandbox.json")
            policy = os.path.join(config, "sb", "config.yaml")
            standalone = standalone_policy(policy)
            nix = {"runtime": "standalone", "policy_yaml": policy}
        if not msb_home or not msb_config:
            raise SbError("请在 sb 配置中指定 msb_home 和 msb_config，或设置 MSB_HOME 和 MSB_CONFIG_PATH")
        runtime_dir = None
        if nix.get("runtime") == "standalone":
            runtime_dir = os.path.realpath(os.path.join(msb_home, "runtime"))
            settings = standalone or {}
            mise = {
                "host_dir": os.path.join(os.path.dirname(msb_home), "sb-mise", "aarch64-linux"),
                "guest_mount": "/opt/sandbox-mise",
                "url_replacements_file": "",
                **mapping(settings.get("mise"), "mise"),
            }
            mise["host_dir"] = expand_path(required(mise, "host_dir", str, "mise"), home)
            if not os.path.isabs(mise["host_dir"]) or os.path.realpath(mise["host_dir"]) in ("/", os.path.realpath(home)):
                raise SbError("mise.host_dir 必须是 Linux 工具专用目录的绝对路径")
            guest_mount = required(mise, "guest_mount", str, "mise")
            if not os.path.isabs(guest_mount) or os.path.normpath(guest_mount) == "/":
                raise SbError("mise.guest_mount 必须是绝对路径")
            replacements = required(mise, "url_replacements_file", str, "mise")
            mise["url_replacements_file"] = expand_path(replacements, home) if replacements else ""
            credentials = settings.get("host_credentials", False)
            if not isinstance(credentials, bool):
                raise SbError("host_credentials 必须是布尔值")
            files = mapping(settings.get("host_secret_files"), "host_secret_files")
            secrets = mapping(settings.get("secrets"), "secrets")
            for name, file in files.items():
                if not credentials or name not in secrets:
                    raise SbError(f"host_secret_files.{name} 需要启用 host_credentials 并声明同名 secret")
                if not isinstance(file, str) or not os.path.isabs(file):
                    raise SbError(f"host_secret_files.{name} 必须是绝对路径")
            nix.update(
                launcher=f"{RUNTIME_MOUNT}/standalone.sh",
                guest_status=f"{RUNTIME_MOUNT}/standalone.sh",
                guest_sync=None,
                guest={"config_mount": "", "contexts_dir": "/run/sb/contexts", "data_dir": "/var/lib/sb"},
                publish_dir="",
                sync_lock="",
                mise=mise,
                host_credentials=credentials,
                host_secret_files=files,
                snapshot_cmd=[],
            )
        guest = nix["guest"]
        delegate = nix.get("delegate") or {}
        return Config(
            msb_home=msb_home,
            runtime_dir=runtime_dir,
            policy_yaml=nix["policy_yaml"],
            standalone=standalone,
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
