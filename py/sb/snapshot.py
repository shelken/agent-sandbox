from __future__ import annotations

import hashlib
import json
import os
import secrets
import shlex
import shutil
import time
from pathlib import Path

from .config import Config
from .errors import SbError

_AGENT_WHITELIST = ("settings.json", "models.json", "keybindings.json", "themes", "skills", "extensions")
_EXCLUDED = {"auth.json", "sessions", ".DS_Store", "__pycache__"}
_RETENTION = 7 * 24 * 60 * 60


def _excluded(name: str) -> bool:
    if name in _EXCLUDED:
        return True
    if name == ".env" or name.startswith(".env."):
        return True
    return name.endswith((".key", ".pem"))


def _collect_agent(home: str) -> tuple[dict[str, tuple[bytes, bool]], list[str], bool]:
    root = os.path.join(home, ".pi", "agent")
    entries: dict[str, tuple[bytes, bool]] = {}
    declared: list[str] = []
    if not os.path.isdir(root):
        return entries, declared, False
    boundary = os.path.realpath(root)

    def inside(path: str) -> bool:
        real = os.path.realpath(path)
        return real == boundary or real.startswith(boundary + os.sep)

    def files(path: str, rel: str) -> list[tuple[str, str]]:
        if os.path.isfile(path):
            return [(rel, path)]
        out: list[tuple[str, str]] = []
        if not os.path.isdir(path):
            return out
        for name in sorted(os.listdir(path)):
            child = os.path.join(path, name)
            if _excluded(name) or (os.path.islink(child) and not os.path.exists(child)) or not inside(child):
                continue
            out += files(child, f"{rel}/{name}")
        return out

    for name in _AGENT_WHITELIST:
        src = os.path.join(root, name)
        if (os.path.islink(src) and not os.path.exists(src)) or not inside(src):
            continue
        found = files(src, name)
        for rel, path in found:
            entries[f".pi/agent/{rel}"] = (Path(path).read_bytes(), bool(os.stat(path).st_mode & 0o111))
        if found:
            declared.append(f".pi/agent/{name}")
    return entries, sorted(declared), True


def _guest_env(cfg: Config) -> str:
    config_mount = shlex.quote(cfg.guest_config_mount)
    data_dir = shlex.quote(cfg.guest_data_dir)
    lines = [
        "export HOME=/root",
        f"export SB_CONFIG_MOUNT={config_mount}",
        'export SB_CONFIG_DIR="${SB_CONFIG_DIR:-$SB_CONFIG_MOUNT/current}"',
        f"export SB_CONTEXTS_DIR={shlex.quote(cfg.guest_contexts_dir)}",
        f"export SB_DATA_DIR={data_dir}",
        f"export SB_MISE_LAYER={shlex.quote(cfg.mise_guest_mount)}",
        'export XDG_CONFIG_HOME="$SB_DATA_DIR/xdg/config"',
        'export XDG_DATA_HOME="$SB_DATA_DIR/xdg/data"',
        'export XDG_CACHE_HOME="$SB_DATA_DIR/xdg/cache"',
        'export XDG_STATE_HOME="$SB_DATA_DIR/xdg/state"',
        'export SB_MISE_DATA_DIR="$SB_MISE_LAYER/data"',
        'export SB_MISE_CACHE_DIR="$SB_MISE_LAYER/cache"',
        'export MISE_DATA_DIR="$SB_MISE_DATA_DIR"',
        'export MISE_CACHE_DIR="$XDG_CACHE_HOME/mise"',
        'export MISE_STATE_DIR="$XDG_STATE_HOME/mise"',
        'export MISE_SHIMS_DIR="$XDG_DATA_HOME/mise/shims"',
        'export MISE_SYSTEM_CONFIG_FILE="$SB_CONFIG_DIR/mise.toml"',
        'export MISE_GLOBAL_CONFIG_FILE="$SB_DATA_DIR/mise/config.toml"',
        "export MISE_PREFER_OFFLINE=1",
        "export GIT_SSL_CAINFO=/etc/ssl/certs/ca-certificates.crt",
        'export PATH="$MISE_SHIMS_DIR:$SB_CONFIG_DIR/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin${PATH:+:$PATH}"',
        'mkdir -p "$SB_DATA_DIR/mise" "$XDG_DATA_HOME/mise" "$XDG_CACHE_HOME/mise" "$XDG_CONFIG_HOME/mise" "$XDG_STATE_HOME/mise" "$MISE_SHIMS_DIR"',
    ]
    return "\n".join(lines) + "\n"


def _build_entries(cfg: Config) -> dict[str, tuple[bytes, bool]]:
    guest = os.environ.get("SB_GUEST_DIR")
    if not guest:
        guest = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", "..", "guest"))
    if not os.path.isdir(guest):
        raise SbError(f"找不到 guest 脚本目录: {guest}")

    entries: dict[str, tuple[bytes, bool]] = {}
    for name in sorted(os.listdir(guest)):
        if name.endswith(".sh"):
            entries[f"runtime/{name}"] = (Path(os.path.join(guest, name)).read_bytes(), True)
    entries["guest-env.sh"] = (_guest_env(cfg).encode(), False)
    tool_lines = ["[tools]"]
    for name in sorted(cfg.tools):
        tool_lines.append(f"{json.dumps(name)} = {json.dumps(cfg.tools[name])}")
    entries["mise.toml"] = (("\n".join(tool_lines) + "\n").encode(), False)
    entries["post-install.sh"] = (b"#!/usr/bin/env bash\nset -euo pipefail\n", True)
    agent_entries, declared, has_agent = _collect_agent(cfg.home)
    entries.update(agent_entries)
    entries["declared-paths"] = ("".join(f"{path}\n" for path in declared).encode(), False)
    entries["writable-roots"] = (b".pi\n" if has_agent else b"", False)
    return entries


def ensure_published(cfg: Config) -> str:
    if cfg.external_publish:
        current = os.path.join(cfg.publish_dir, "current")
        if not os.path.isdir(current):
            raise SbError(f"沙箱配置尚未发布：{current} 不存在，请先发布沙箱配置")
        return cfg.publish_dir

    entries = _build_entries(cfg)
    digest = hashlib.sha256()
    for rel in sorted(entries):
        data, executable = entries[rel]
        digest.update(rel.encode() + b"\0" + (b"1" if executable else b"0") + hashlib.sha256(data).hexdigest().encode() + b"\n")
    version = f"v-{digest.hexdigest()[:16]}"
    publish_dir = cfg.publish_dir
    current = os.path.join(publish_dir, "current")
    os.makedirs(publish_dir, exist_ok=True)
    version_dir = os.path.join(publish_dir, version)

    if not (os.path.isdir(version_dir) and os.path.islink(current) and os.path.realpath(current) == os.path.realpath(version_dir)):
        tmp = os.path.join(publish_dir, f".{version}.tmp.{os.getpid()}.{secrets.token_hex(4)}")
        os.makedirs(tmp)
        try:
            for rel in sorted(entries):
                data, executable = entries[rel]
                dest = os.path.join(tmp, rel)
                os.makedirs(os.path.dirname(dest), exist_ok=True)
                with open(dest, "wb") as f:
                    f.write(data)
                os.chmod(dest, 0o755 if executable else 0o644)
            for root, dirs, _ in os.walk(tmp):
                os.chmod(root, 0o755)
                for directory in dirs:
                    os.chmod(os.path.join(root, directory), 0o755)
            if os.path.isdir(version_dir):
                shutil.rmtree(tmp, ignore_errors=True)
            else:
                try:
                    os.replace(tmp, version_dir)
                except OSError:
                    if not os.path.isdir(version_dir):
                        raise
                    shutil.rmtree(tmp, ignore_errors=True)
        finally:
            if os.path.exists(tmp):
                shutil.rmtree(tmp, ignore_errors=True)
        link = os.path.join(publish_dir, f".current.new.{os.getpid()}.{secrets.token_hex(4)}")
        os.symlink(version, link)
        os.replace(link, current)

    cutoff = time.time() - _RETENTION
    for name in os.listdir(publish_dir):
        path = os.path.join(publish_dir, name)
        if not name.startswith("v-") or name == version or not os.path.isdir(path) or os.path.islink(path):
            continue
        try:
            if os.stat(path).st_mtime < cutoff:
                shutil.rmtree(path, ignore_errors=True)
        except OSError:
            continue
    return publish_dir
