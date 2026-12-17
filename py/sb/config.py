from __future__ import annotations

import json
import os
import platform
from dataclasses import dataclass
from typing import Any, Mapping

from .ceiling import DEFAULT_IMAGE, Ceiling, expand_path
from .errors import SbError
from .yamlio import load_mapping, mapping, str_list

VM_NAME = "sb-main"

__all__ = ["Config", "DEFAULT_IMAGE", "VM_NAME"]


def _str_map(value: Any, where: str) -> dict[str, str]:
    out: dict[str, str] = {}
    for key, item in mapping(value, where).items():
        if not isinstance(key, str) or not key or not isinstance(item, str):
            raise SbError(f"{where} 必须是非空字符串到字符串的映射: {json.dumps({key: item}, ensure_ascii=False)}")
        out[key] = item
    return out


def _bool(value: Any, default: bool, where: str) -> bool:
    if value is None:
        return default
    if not isinstance(value, bool):
        raise SbError(f"{where} 必须是布尔值")
    return value


def _str(value: Any, default: str, where: str) -> str:
    if value is None:
        return default
    if not isinstance(value, str):
        raise SbError(f"{where} 必须是字符串")
    return value


def _mise_platform() -> str:
    machine = platform.machine().lower()
    if machine in ("arm64", "aarch64"):
        return "aarch64-linux"
    if machine in ("x86_64", "amd64"):
        return "x86_64-linux"
    return f"{machine}-linux"


@dataclass(frozen=True)
class Config:
    msb_home: str
    msb_config: str
    msb_config_explicit: bool
    publish_dir: str
    external_publish: bool
    mount_nix_store: bool
    launcher: str
    guest_status: str
    sync_lock: str
    guest_sync: str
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
    host_commands: Mapping[str, str]
    guest_env: Mapping[str, str]
    tools: Mapping[str, str]
    writable_roots: tuple[str, ...]
    declared_files: Mapping[str, str]
    home: str
    ceiling: Ceiling
    msb_env: Mapping[str, str]

    @property
    def approval_dir(self) -> str:
        return os.path.join(self.msb_home, "approvals")

    @property
    def lock_dir(self) -> str:
        return os.path.join(self.msb_home, "locks")

    @staticmethod
    def load(env: Mapping[str, str] = os.environ) -> "Config":
        home = env.get("HOME", "")
        explicit = env.get("SB_CONFIG")
        if explicit is not None:
            if not explicit:
                raise SbError("SB_CONFIG 不能为空；请提供统一配置文件路径")
            if not os.path.isfile(explicit):
                raise SbError(f"找不到 SB_CONFIG 指定的配置文件: {explicit}")
            return Config._from_unified(load_mapping(explicit), env, home, explicit)

        legacy = env.get("SB_CONFIG_FILE")
        if legacy:
            return Config._from_legacy(legacy, env, home)

        default_path = os.path.join(env.get("XDG_CONFIG_HOME") or os.path.join(home, ".config"), "sb", "config.yaml")
        raw = load_mapping(default_path) if os.path.isfile(default_path) else {}
        return Config._from_unified(raw, env, home, default_path)

    @staticmethod
    def _from_unified(raw: dict[str, Any], env: Mapping[str, str], home: str, where: str) -> "Config":
        ceiling = Ceiling.from_mapping(raw, home, where, strict=False)

        mise_raw = mapping(raw.get("mise"), f"{where} 的 mise")
        delegate_raw = mapping(raw.get("delegate"), f"{where} 的 delegate")
        guest_raw = mapping(raw.get("guest"), f"{where} 的 guest")

        msb_home = expand_path(env.get("MSB_HOME") or _str(raw.get("msb_home"), os.path.join(home, "Data", "sandboxes", "msb"), f"{where} 的 msb_home"), home)
        msb_config_env = env.get("MSB_CONFIG_PATH") or None
        msb_config_raw = msb_config_env if msb_config_env is not None else raw.get("msb_config") or None
        msb_config_explicit = msb_config_raw is not None
        msb_config = expand_path(_str(msb_config_raw, "", f"{where} 的 msb_config"), home) if msb_config_explicit else os.path.join(msb_home, "microsandbox-config.json")

        mount_nix_store = _bool(raw.get("mount_nix_store"), False, f"{where} 的 mount_nix_store")

        publish_raw = raw.get("publish_dir") or None
        if publish_raw is not None:
            publish_dir = expand_path(_str(publish_raw, "", f"{where} 的 publish_dir"), home)
            external_publish = mount_nix_store
        elif mount_nix_store and os.path.isdir(os.path.join(home, ".config", "sandbox", "current")):
            publish_dir = os.path.join(home, ".config", "sandbox")
            external_publish = True
        else:
            publish_dir = os.path.join(home, "Data", "sandboxes", "config")
            external_publish = False

        mise_host_dir = expand_path(
            _str(mise_raw.get("host_dir"), os.path.join(home, "Data", "sandboxes", "mise", _mise_platform()), f"{where} 的 mise.host_dir"),
            home,
        )
        mise_url_replacements_file = expand_path(_str(mise_raw.get("url_replacements_file"), "", f"{where} 的 mise.url_replacements_file"), home)
        npm_rc_file = expand_path(_str(raw.get("npm_rc_file"), "", f"{where} 的 npm_rc_file"), home)
        delegate_root_dir = expand_path(
            _str(delegate_raw.get("root_dir"), os.path.join(home, "Code", ".delegate"), f"{where} 的 delegate.root_dir"),
            home,
        )

        guest_config_mount = _str(guest_raw.get("config_mount"), "/run/sandbox-config", f"{where} 的 guest.config_mount")
        guest_contexts_dir = _str(guest_raw.get("contexts_dir"), "/run/sandbox/contexts", f"{where} 的 guest.contexts_dir")
        guest_data_dir = _str(guest_raw.get("data_dir"), "/data", f"{where} 的 guest.data_dir")

        host_secret_files = {name: expand_path(path, home) for name, path in _str_map(raw.get("host_secret_files"), f"{where} 的 host_secret_files").items()}
        declared_files = {target: expand_path(path, home) for target, path in _str_map(raw.get("declared_files"), f"{where} 的 declared_files").items()}

        return Config(
            msb_home=msb_home,
            msb_config=msb_config,
            msb_config_explicit=msb_config_explicit,
            publish_dir=publish_dir,
            external_publish=external_publish,
            mount_nix_store=mount_nix_store,
            launcher=_str(raw.get("launcher"), f"{guest_config_mount}/current/runtime/launcher.sh", f"{where} 的 launcher"),
            guest_status=_str(raw.get("guest_status"), f"{guest_config_mount}/current/runtime/guest-status.sh", f"{where} 的 guest_status"),
            sync_lock=expand_path(_str(raw.get("sync_lock"), os.path.join(mise_host_dir, ".sync.lock"), f"{where} 的 sync_lock"), home),
            guest_sync=_str(raw.get("guest_sync"), f"{guest_config_mount}/current/runtime/sync-guest.sh", f"{where} 的 guest_sync"),
            guest_config_mount=guest_config_mount,
            guest_contexts_dir=guest_contexts_dir,
            guest_data_dir=guest_data_dir,
            mise_host_dir=mise_host_dir,
            mise_guest_mount=_str(mise_raw.get("guest_mount"), "/opt/sandbox-mise", f"{where} 的 mise.guest_mount"),
            mise_url_replacements_file=mise_url_replacements_file,
            npm_rc_file=npm_rc_file,
            host_credentials=_bool(raw.get("host_credentials"), False, f"{where} 的 host_credentials"),
            host_secret_files=host_secret_files,
            snapshot_cmd=tuple(str_list(raw.get("snapshot_cmd"), f"{where} 的 snapshot_cmd")),
            delegate_default_node=_str(delegate_raw.get("default_node"), "local", f"{where} 的 delegate.default_node"),
            delegate_nodes=tuple(str_list(delegate_raw.get("nodes"), f"{where} 的 delegate.nodes")),
            delegate_root_dir=delegate_root_dir,
            host_commands=_str_map(raw.get("host_commands"), f"{where} 的 host_commands"),
            guest_env=_str_map(raw.get("guest_env"), f"{where} 的 guest_env"),
            tools=_str_map(raw.get("tools"), f"{where} 的 tools"),
            writable_roots=tuple(str_list(raw.get("writable_roots"), f"{where} 的 writable_roots")),
            declared_files=declared_files,
            home=home,
            ceiling=ceiling,
            msb_env={**env, "MSB_HOME": msb_home, "MSB_CONFIG_PATH": msb_config},
        )

    @staticmethod
    def _from_legacy(path: str, env: Mapping[str, str], home: str) -> "Config":
        with open(path, encoding="utf-8") as f:
            nix = json.load(f)
        msb_config = env.get("MSB_CONFIG_PATH") or nix["msb_config"]
        msb_home = env.get("MSB_HOME") or nix["msb_home"]
        guest = nix["guest"]
        delegate = nix.get("delegate") or {}
        mise = nix["mise"]
        return Config(
            msb_home=msb_home,
            msb_config=msb_config,
            msb_config_explicit=True,
            publish_dir=nix["publish_dir"],
            external_publish=True,
            mount_nix_store=True,
            launcher=nix["launcher"],
            guest_status=nix["guest_status"],
            sync_lock=nix["sync_lock"],
            guest_sync=nix["guest_sync"],
            guest_config_mount=guest["config_mount"],
            guest_contexts_dir=guest["contexts_dir"],
            guest_data_dir=guest["data_dir"],
            mise_host_dir=mise["host_dir"],
            mise_guest_mount=mise["guest_mount"],
            mise_url_replacements_file=mise.get("url_replacements_file", ""),
            npm_rc_file=nix.get("npm_rc_file", ""),
            host_credentials=nix["host_credentials"],
            host_secret_files=nix["host_secret_files"],
            snapshot_cmd=tuple(nix["snapshot_cmd"]),
            delegate_default_node=delegate.get("default_node") or "local",
            delegate_nodes=tuple(delegate.get("nodes", ())),
            delegate_root_dir=delegate.get("root_dir") or os.path.join(home, "Code", ".delegate"),
            host_commands={},
            guest_env={},
            tools={},
            writable_roots=(),
            declared_files={},
            home=home,
            ceiling=Ceiling.load(nix["policy_yaml"], home),
            msb_env={**env, "MSB_HOME": msb_home, "MSB_CONFIG_PATH": msb_config},
        )
