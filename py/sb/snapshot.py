from __future__ import annotations

import hashlib
import json
import os
import re
import secrets
import shlex
import shutil
import time
from pathlib import Path

from .config import Config
from .errors import SbError

_AGENT_WHITELIST = ("settings.json", "models.json", "keybindings.json", "themes", "skills", "extensions")
_EXCLUDED_NAMES = {"auth.json", "sessions", ".DS_Store", "__pycache__"}
_RETENTION_SECONDS = 7 * 24 * 60 * 60
_ENV_KEY = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*$")


def _excluded(name: str) -> bool:
    if name in _EXCLUDED_NAMES:
        return True
    if name == ".env" or name.startswith(".env."):
        return True
    return name.endswith(".key") or name.endswith(".pem")


def _guest_dir() -> Path:
    override = os.environ.get("SB_GUEST_DIR")
    if override:
        return Path(override)
    return Path(__file__).resolve().parent.parent.parent / "guest"


def _is_executable(path: str) -> bool:
    return bool(os.stat(path).st_mode & 0o111)


def _within(root: str, path: str) -> bool:
    real_root = os.path.realpath(root)
    real_path = os.path.realpath(path)
    return real_path == real_root or real_path.startswith(real_root + os.sep)


def _collect_dir(root: str, skip_excluded: bool, prefix: str = "", boundary: str | None = None) -> list[tuple[str, str]]:
    out: list[tuple[str, str]] = []
    for name in sorted(os.listdir(root)):
        if skip_excluded and _excluded(name):
            continue
        path = os.path.join(root, name)
        if os.path.islink(path) and not os.path.exists(path):
            continue
        if boundary is not None and not _within(boundary, path):
            continue
        rel = f"{prefix}/{name}" if prefix else name
        if os.path.isdir(path):
            out.extend(_collect_dir(path, skip_excluded, rel, boundary))
        elif os.path.isfile(path):
            out.append((rel, path))
    return out


def _guest_env_script(cfg: Config) -> str:
    home = "/root"
    config_mount = cfg.guest_config_mount
    lines = [
        f"export HOME={shlex.quote(home)}",
        f"export SB_CONFIG_MOUNT={shlex.quote(config_mount)}",
        f'export SB_CONFIG_DIR="${{SB_CONFIG_DIR:-$SB_CONFIG_MOUNT/current}}"',
        f"export SB_CONTEXTS_DIR={shlex.quote(cfg.guest_contexts_dir)}",
        f"export SB_DATA_DIR={shlex.quote(cfg.guest_data_dir)}",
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
    ]
    for key in sorted(cfg.guest_env):
        lines.append(f"export {key}={shlex.quote(cfg.guest_env[key])}")
    lines.append('export PATH="$MISE_SHIMS_DIR:$SB_CONFIG_DIR/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin${PATH:+:$PATH}"')
    lines.append(
        'mkdir -p "$SB_DATA_DIR/mise" "$XDG_DATA_HOME/mise" "$XDG_CACHE_HOME/mise" "$XDG_CONFIG_HOME/mise" '
        '"$XDG_STATE_HOME/mise" "$MISE_SHIMS_DIR"'
    )
    return "\n".join(lines) + "\n"


def _mise_toml(cfg: Config) -> str:
    lines = ["[tools]"]
    for name in sorted(cfg.tools):
        lines.append(f"{json.dumps(name)} = {json.dumps(cfg.tools[name])}")
    return "\n".join(lines) + "\n"


def _disabled_command(cmd: str, reason: str) -> str:
    return (
        "#!/usr/bin/env bash\n"
        "set -euo pipefail\n"
        f"echo {shlex.quote(f'[-] 错误: {cmd} 在沙箱内被禁用: {reason}')} >&2\n"
        "exit 127\n"
    )


def _normalize_target(target: str) -> str:
    if target.startswith("~/"):
        target = target[2:]
    target = target.lstrip("/")
    if not target or "/../" in f"/{target}/" or target in (".", ".."):
        raise SbError(f"declared_files 的目标路径不合法: {target}")
    return target


def _validate_writable_root(root: str) -> None:
    if not root or root.startswith("/") or root.endswith("/") or ".." in root or root == ".config" or root.startswith(".config/"):
        raise SbError(f"writable_roots 不合法: {root!r}（不能为空、以 / 开头或结尾、包含 ..，也不能是 .config 或其子路径）")


def _validate_env_keys(env: dict[str, str]) -> None:
    for key in env:
        if not _ENV_KEY.match(key):
            raise SbError(f"guest_env 变量名不合法: {key!r}")


def _validate_command_names(commands: dict[str, str]) -> None:
    for cmd in commands:
        if not cmd or "/" in cmd or cmd in (".", ".."):
            raise SbError(f"host_commands 命令名不合法: {cmd!r}")


def _under_any(roots: set[str], path: str) -> bool:
    return any(path == root or path.startswith(root + "/") for root in roots)



def _collect_entries(cfg: Config) -> tuple[dict[str, tuple[bytes, bool]], list[str], list[str]]:
    entries: dict[str, tuple[bytes, bool]] = {}
    declared: set[str] = set()
    for root in cfg.writable_roots:
        _validate_writable_root(root)
    _validate_env_keys(dict(cfg.guest_env))
    _validate_command_names(dict(cfg.host_commands))

    guest = _guest_dir()
    if not guest.is_dir():
        raise SbError(f"找不到 guest 脚本目录: {guest}")
    for path in sorted(guest.glob("*.sh")):
        entries[f"runtime/{path.name}"] = (path.read_bytes(), True)

    entries["guest-env.sh"] = (_guest_env_script(cfg).encode(), False)
    entries["mise.toml"] = (_mise_toml(cfg).encode(), False)
    entries["post-install.sh"] = (b"#!/usr/bin/env bash\nset -euo pipefail\n", True)
    for cmd, reason in sorted(cfg.host_commands.items()):
        entries[f"bin/{cmd}"] = (_disabled_command(cmd, reason).encode(), True)

    agent_root = os.path.join(cfg.home, ".pi", "agent")
    agent_discovered = os.path.isdir(agent_root)
    if agent_discovered:
        for name in _AGENT_WHITELIST:
            if _excluded(name):
                continue
            src = os.path.join(agent_root, name)
            if os.path.islink(src) and not os.path.exists(src):
                continue
            if not _within(agent_root, src):
                continue
            if os.path.isdir(src):
                files = _collect_dir(src, True, boundary=os.path.realpath(agent_root))
                for sub, path in files:
                    entries[f".pi/agent/{name}/{sub}"] = (Path(path).read_bytes(), _is_executable(path))
                if files:
                    declared.add(f".pi/agent/{name}")
            elif os.path.isfile(src):
                entries[f".pi/agent/{name}"] = (Path(src).read_bytes(), _is_executable(src))
                declared.add(f".pi/agent/{name}")

    for raw_target, host_path in sorted(cfg.declared_files.items()):
        target = _normalize_target(raw_target)
        bin_entry = target.startswith("bin/")
        if os.path.isdir(host_path):
            files = _collect_dir(host_path, False)
            for sub, path in files:
                entries[f"{target}/{sub}"] = (Path(path).read_bytes(), _is_executable(path))
            if not bin_entry:
                declared.add(target)
        elif os.path.isfile(host_path):
            entries[target] = (Path(host_path).read_bytes(), _is_executable(host_path))
            if not bin_entry:
                declared.add(target)
        else:
            raise SbError(f"declared_files 中声明的路径不存在: {host_path}")

    writable = set(cfg.writable_roots)
    if agent_discovered or any(p == ".pi" or p.startswith(".pi/") for p in declared):
        writable.add(".pi")
    for path in sorted(declared):
        if not path.startswith(".config/") and not _under_any(writable, path):
            raise SbError(f"declared-paths 条目 {path} 必须位于某个 writable_roots 下或以 .config/ 开头")
    writable_list = sorted(writable)

    declared_paths = sorted(declared)
    entries["declared-paths"] = (("\n".join(declared_paths) + ("\n" if declared_paths else "")).encode(), False)
    entries["writable-roots"] = (("\n".join(writable_list) + ("\n" if writable_list else "")).encode(), False)
    return entries, declared_paths, writable_list


def _digest(entries: dict[str, tuple[bytes, bool]]) -> str:
    h = hashlib.sha256()
    for rel in sorted(entries):
        data, executable = entries[rel]
        h.update(rel.encode() + b"\0" + (b"1" if executable else b"0") + hashlib.sha256(data).hexdigest().encode() + b"\n")
    return h.hexdigest()


def _write_version_dir(tmp: str, entries: dict[str, tuple[bytes, bool]]) -> None:
    for rel in sorted(entries):
        data, executable = entries[rel]
        dest = os.path.join(tmp, rel)
        os.makedirs(os.path.dirname(dest), exist_ok=True)
        with open(dest, "wb") as f:
            f.write(data)
        os.chmod(dest, 0o755 if executable else 0o644)
    for root, dirs, _ in os.walk(tmp):
        os.chmod(root, 0o755)
        for d in dirs:
            os.chmod(os.path.join(root, d), 0o755)


def _cleanup_old(publish_dir: str, keep: str) -> None:
    cutoff = time.time() - _RETENTION_SECONDS
    for name in os.listdir(publish_dir):
        if not name.startswith("v-") or name == keep:
            continue
        path = os.path.join(publish_dir, name)
        if not os.path.isdir(path) or os.path.islink(path):
            continue
        try:
            if os.stat(path).st_mtime < cutoff:
                shutil.rmtree(path, ignore_errors=True)
        except OSError:
            continue


def _publish(cfg: Config) -> str:
    entries, _, _ = _collect_entries(cfg)
    version = f"v-{_digest(entries)[:16]}"
    publish_dir = cfg.publish_dir
    os.makedirs(publish_dir, exist_ok=True)
    version_dir = os.path.join(publish_dir, version)
    current = os.path.join(publish_dir, "current")

    if os.path.isdir(version_dir) and os.path.islink(current) and os.path.realpath(current) == os.path.realpath(version_dir):
        _cleanup_old(publish_dir, version)
        return publish_dir

    tmp = os.path.join(publish_dir, f".{version}.tmp.{os.getpid()}.{secrets.token_hex(4)}")
    os.makedirs(tmp)
    try:
        _write_version_dir(tmp, entries)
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
    _cleanup_old(publish_dir, version)
    return publish_dir


def ensure_published(cfg: Config) -> str:
    if cfg.external_publish:
        current = os.path.join(cfg.publish_dir, "current")
        if not os.path.isdir(current):
            raise SbError(f"沙箱配置尚未发布：{current} 不存在，请先发布沙箱配置")
        return cfg.publish_dir
    return _publish(cfg)
