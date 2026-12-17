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
RUNTIME_MOUNT = "/opt/sb/runtime"

__all__ = ["Config", "DEFAULT_IMAGE", "RUNTIME_MOUNT", "VM_NAME"]


def _map(value: Any, where: str, home: str = "", expand: bool = False) -> dict[str, str]:
    out: dict[str, str] = {}
    for key, item in mapping(value, where).items():
        if not isinstance(key, str) or not key or not isinstance(item, str):
            raise SbError(f"{where} 必须是非空字符串到字符串的映射: {json.dumps({key: item}, ensure_ascii=False)}")
        out[key] = expand_path(item, home) if expand else item
    return out


def _opt(data: Mapping[str, Any], key: str, default: str, where: str) -> str:
    value = data.get(key)
    if value is None:
        return default
    if not isinstance(value, str):
        raise SbError(f"{where} 的 {key} 必须是字符串")
    return value


def _platform() -> str:
    machine = platform.machine().lower()
    mapping_by_machine = {
        "arm64": "aarch64-linux",
        "aarch64": "aarch64-linux",
        "x86_64": "x86_64-linux",
        "amd64": "x86_64-linux",
    }
    return mapping_by_machine.get(machine, f"{machine}-linux")


@dataclass(frozen=True)
class Config:
    msb_home: str
    msb_config: str
    publish_dir: str
    runtime_dir: str
    config_source: str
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
    tools: Mapping[str, str]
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
            raw = load_mapping(explicit)
            ceiling = Ceiling.from_mapping(raw, home, explicit, defaults=True)
            return Config._build(raw, ceiling, env, home, where=explicit, config_source=explicit)

        legacy = env.get("SB_CONFIG_FILE")
        if legacy:
            with open(legacy, encoding="utf-8") as f:
                raw = json.load(f)
            return Config._build(raw, Ceiling.load(raw["policy_yaml"], home), env, home, legacy=True)

        default_path = os.path.join(env.get("XDG_CONFIG_HOME") or os.path.join(home, ".config"), "sb", "config.yaml")
        exists = os.path.isfile(default_path)
        raw = load_mapping(default_path) if exists else {}
        source = default_path if exists else "~/.config/sb/config.yaml"
        ceiling = Ceiling.from_mapping(raw, home, default_path, defaults=True)
        return Config._build(raw, ceiling, env, home, where=default_path, config_source=source)

    @staticmethod
    def _build(
        raw: dict[str, Any],
        ceiling: Ceiling,
        env: Mapping[str, str],
        home: str,
        *,
        legacy: bool = False,
        where: str = "sb.yaml",
        config_source: str = "sb.yaml",
    ) -> "Config":
        mount_raw = raw.get("mount_nix_store")
        if mount_raw is not None and not isinstance(mount_raw, bool):
            raise SbError(f"{where} 的 mount_nix_store 必须是布尔值")
        mount_nix_store = True if legacy else bool(mount_raw)

        if legacy:
            publish_dir, external_publish = raw["publish_dir"], True
        elif raw.get("publish_dir"):
            publish_dir = expand_path(_opt(raw, "publish_dir", "", where), home)
            external_publish = mount_nix_store
        elif mount_nix_store and os.path.isdir(os.path.join(home, ".config", "sandbox", "current")):
            # 未挂 /nix/store 时不直挂该发布目录，避免沙箱内 Nix 包装脚本的软链成为断链
            publish_dir = os.path.join(home, ".config", "sandbox")
            external_publish = True
        else:
            publish_dir = os.path.join(home, "Data", "sandboxes", "config")
            external_publish = False

        msb_home_value = env.get("MSB_HOME") or _opt(raw, "msb_home", os.path.join(home, "Data", "sandboxes", "msb"), where)
        msb_home = expand_path(msb_home_value, home)
        msb_config = expand_path(_opt(raw, "msb_config", "", where), home)
        msb_config = env.get("MSB_CONFIG_PATH") or msb_config
        msb_env = {
            **env,
            "MSB_HOME": msb_home,
            "MSB_CONFIG_PATH": msb_config or os.path.join(msb_home, "microsandbox-config.json"),
        }

        guest = mapping(raw.get("guest"), f"{where} 的 guest")
        mise = mapping(raw.get("mise"), f"{where} 的 mise")
        delegate = mapping(raw.get("delegate"), f"{where} 的 delegate")
        mise_host_dir = expand_path(
            _opt(mise, "host_dir", os.path.join(home, "Data", "sandboxes", "mise", _platform()), where),
            home,
        )
        host_credentials = raw.get("host_credentials", False)
        if not isinstance(host_credentials, bool):
            raise SbError(f"{where} 的 host_credentials 必须是布尔值")

        if legacy:
            guest_config_mount = _opt(guest, "config_mount", "/run/sandbox-config", where)
            guest_contexts_dir = _opt(guest, "contexts_dir", "/run/sandbox/contexts", where)
            guest_data_dir = _opt(guest, "data_dir", "/data", where)
            mise_guest_mount = _opt(mise, "guest_mount", "/opt/sandbox-mise", where)
            launcher = _opt(raw, "launcher", f"{guest_config_mount}/current/runtime/launcher.sh", where)
            guest_status = _opt(raw, "guest_status", f"{guest_config_mount}/current/runtime/guest-status.sh", where)
            guest_sync = _opt(raw, "guest_sync", f"{guest_config_mount}/current/runtime/sync-guest.sh", where)
            sync_lock = expand_path(_opt(raw, "sync_lock", os.path.join(mise_host_dir, ".sync.lock"), where), home)
        else:
            guest_config_mount = "/run/sandbox-config"
            guest_contexts_dir = "/run/sandbox/contexts"
            guest_data_dir = "/data"
            mise_guest_mount = "/opt/sandbox-mise"
            launcher = f"{RUNTIME_MOUNT}/current/launcher.sh"
            guest_status = f"{RUNTIME_MOUNT}/current/guest-status.sh"
            guest_sync = f"{RUNTIME_MOUNT}/current/sync-guest.sh"
            sync_lock = os.path.join(mise_host_dir, ".sync.lock")

        if legacy or not ceiling.mount_roots:
            default_delegate_root = os.path.join(home, "Code", ".delegate")
        else:
            default_delegate_root = os.path.join(ceiling.mount_roots[0], ".delegate")
        delegate_root_dir = expand_path(_opt(delegate, "root_dir", "", where) or default_delegate_root, home)

        return Config(
            msb_home=msb_home,
            msb_config=msb_config,
            publish_dir=publish_dir,
            runtime_dir="" if legacy else os.path.join(msb_home, "runtime"),
            config_source=config_source,
            external_publish=external_publish,
            mount_nix_store=mount_nix_store,
            launcher=launcher,
            guest_status=guest_status,
            sync_lock=sync_lock,
            guest_sync=guest_sync,
            guest_config_mount=guest_config_mount,
            guest_contexts_dir=guest_contexts_dir,
            guest_data_dir=guest_data_dir,
            mise_host_dir=mise_host_dir,
            mise_guest_mount=mise_guest_mount,
            mise_url_replacements_file=expand_path(_opt(mise, "url_replacements_file", "", where), home),
            npm_rc_file=expand_path(_opt(raw, "npm_rc_file", "", where), home),
            host_credentials=host_credentials,
            host_secret_files=_map(raw.get("host_secret_files"), where, home, True),
            snapshot_cmd=tuple(str_list(raw.get("snapshot_cmd"), f"{where} 的 snapshot_cmd")),
            delegate_default_node=_opt(delegate, "default_node", "local", where),
            delegate_nodes=tuple(str_list(delegate.get("nodes"), f"{where} 的 delegate.nodes")),
            delegate_root_dir=delegate_root_dir,
            tools=_map(raw.get("tools"), where),
            home=home,
            ceiling=ceiling,
            msb_env=msb_env,
        )
