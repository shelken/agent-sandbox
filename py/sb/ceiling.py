from __future__ import annotations

import os
import re
from dataclasses import dataclass
from typing import Any

from .errors import SbError
from .yamlio import load_mapping, mapping, required, str_list

IP = r"[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+"
IP_PORT = re.compile(rf"^{IP}:[0-9]+$")
IP_OR_IP_PORT = re.compile(rf"^{IP}(:[0-9]+)?$")

# PR #14 合并发布 Debian trixie-slim 新镜像后同步替换该摘要
DEFAULT_IMAGE = "ghcr.io/shelken/agent-sandbox/guest@sha256:e9d091515b0ef429f714596e6e61b7f9a26e3f890fa3725e4c8bf707f735bb22"
DEFAULT_NETWORK: dict[str, Any] = {"policy": "public", "allow": ["public", "dns", "private"], "default_grant": []}
DEFAULT_VOLUME: dict[str, Any] = {"name": "sb-main-data", "size": "8G"}


def expand_path(p: str, home: str) -> str:
    if p == "~" or p.startswith("~/"):
        p = home + p[1:]
    return p.replace("${HOME}", home)


def under(root: str, p: str) -> bool:
    return p == root or p.startswith(root + "/")


@dataclass(frozen=True)
class Ceiling:
    image: str
    cpus: int
    memory: str
    volume_name: str
    volume_size: str
    mount_roots: list[str]
    network: dict[str, Any]
    default_grants: list[str]
    default_allow: list[str]
    secrets: dict[str, Any]
    idle_timeout: str | None

    @staticmethod
    def load(path: str, home: str) -> "Ceiling":
        if not os.path.isfile(path):
            raise SbError(f"找不到全局能力上限配置文件: {path}")
        return Ceiling.from_mapping(load_mapping(path), home, "sb.yaml", strict=True)

    @staticmethod
    def from_mapping(raw: dict[str, Any], home: str, where: str = "config.yaml", *, strict: bool = True) -> "Ceiling":
        if strict:
            image = required(raw, "image", str, where)
            cpus = required(raw, "cpus", int, where)
            memory = required(raw, "memory", str, where)
            volume = required(raw, "volume", dict, where)
            volume_name = required(volume, "name", str, f"{where} 的 volume")
            volume_size = required(volume, "size", str, f"{where} 的 volume")
            network_raw = dict(required(raw, "network", dict, where))
            mount_roots_raw = str_list(raw.get("mount_roots"), f"{where} 的 mount_roots")
        else:
            image = required(raw, "image", str, where) if "image" in raw else DEFAULT_IMAGE
            cpus = required(raw, "cpus", int, where) if "cpus" in raw else 4
            memory = required(raw, "memory", str, where) if "memory" in raw else "8G"
            volume_raw = required(raw, "volume", dict, where) if "volume" in raw else {}
            volume = {**DEFAULT_VOLUME, **volume_raw}
            volume_name = required(volume, "name", str, f"{where} 的 volume")
            volume_size = required(volume, "size", str, f"{where} 的 volume")
            network_raw = dict(required(raw, "network", dict, where)) if "network" in raw else dict(DEFAULT_NETWORK)
            mount_roots_raw = str_list(raw.get("mount_roots"), f"{where} 的 mount_roots") if "mount_roots" in raw else ["~/workspace"]

        grants = str_list(network_raw.pop("default_grant", None), f"{where} 的 network.default_grant")
        for grant in grants:
            if not IP_PORT.match(grant):
                raise SbError(f"{where} network.default_grant 只接受 IP:端口: {grant}")
        allow = str_list(network_raw.get("allow"), f"{where} 的 network.allow")

        secrets = mapping(raw.get("secrets"), f"{where} 的 secrets")
        for name, secret in secrets.items():
            if not str_list(mapping(secret, f"{where} 的 secrets.{name}").get("allow"), f"{where} 的 secrets.{name}.allow"):
                raise SbError(f"{where} 的 secrets.{name} 至少要有一个 allow 目标，msb 不接受没有替换目标的 secret")

        return Ceiling(
            image=image,
            cpus=cpus,
            memory=memory,
            volume_name=volume_name,
            volume_size=volume_size,
            mount_roots=[expand_path(r, home) for r in mount_roots_raw],
            network=network_raw,
            default_grants=grants,
            default_allow=[a for a in allow if a.startswith("host:tcp:")],
            secrets=secrets,
            idle_timeout=required(raw, "idle_timeout", str, where) if "idle_timeout" in raw else None,
        )
