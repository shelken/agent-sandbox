from __future__ import annotations

import shutil
import tempfile
from pathlib import Path

from .ceiling import expand_path
from .config import Config
from .errors import SbError
from .yamlio import mapping, required

PI_ROOT = ".pi/agent"
PI_FILES = ("settings.json", "keybindings.json", "permissions.yaml", "AGENTS.md")


def _store_path(path: Path) -> Path:
    resolved = path.resolve(strict=True)
    if not resolved.is_relative_to("/nix/store"):
        raise SbError(f"沙箱发布配置包含 Nix Store 外的路径：{path}")
    return resolved


def _copy_store_entry(src: Path, dest: Path) -> None:
    src = _store_path(src)
    if src.is_dir():
        dest.mkdir(parents=True)
        for child in src.iterdir():
            _copy_store_entry(child, dest / child.name)
    else:
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(src, dest)


def _copy_manifest(source: Path, dest: Path) -> None:
    roots = _store_path(source / "writable-roots").read_text().splitlines()
    paths = _store_path(source / "declared-paths").read_text().splitlines()
    for name in roots + paths:
        if not Path(name).parts or Path(name).is_absolute() or ".." in Path(name).parts:
            raise SbError(f"沙箱发布清单中的路径无效：{name}")
    for name in paths:
        if not name.startswith(".config/") and not any(name.startswith(root + "/") for root in roots):
            raise SbError(f"沙箱配置不在声明的可写根内：{name}")
        _copy_store_entry(source / name, dest / name)
    for name in ("declared-paths", "writable-roots"):
        _copy_store_entry(source / name, dest / name)


def _copy_pi(source: Path | None, dest: Path) -> None:
    paths = []
    if source:
        source = source.resolve()
        target = dest / PI_ROOT
        target.mkdir(parents=True)
        for name in PI_FILES:
            entry = source / name
            if entry.is_file() and entry.resolve().is_relative_to(source):
                shutil.copyfile(entry, target / name)
                paths.append(f"{PI_ROOT}/{name}\n")
    (dest / "declared-paths").write_text("".join(paths))
    (dest / "writable-roots").write_text(f"{PI_ROOT}\n")


def _publish_tools(cfg: Config, runtime: Path, published: Path) -> None:
    custom = Path(cfg.policy_yaml).with_name("mise.toml")
    if custom.is_file():
        content = custom.read_bytes()
    elif cfg.standalone is not None and published.is_symlink():
        content = _store_path(published / "mise.toml").read_bytes()
    else:
        content = b'[tools]\npi = "latest"\noh-my-pi = "latest"\n'

    dest = runtime / "mise.toml"
    if dest.is_file() and dest.read_bytes() == content:
        return
    with tempfile.NamedTemporaryFile(dir=runtime, delete=False) as tmp:
        tmp.write(content)
    Path(tmp.name).replace(dest)


def publish_config(cfg: Config, runtime: Path) -> None:
    agents = mapping((cfg.standalone or {}).get("agents"), "agents")
    pi = mapping(agents.get("pi"), "agents.pi")
    home = Path(cfg.home)
    published = home / ".config/sandbox/current"
    _publish_tools(cfg, runtime, published)
    current = runtime / "config/current"
    manifest = None
    source = None
    if "config_source" in pi:
        source = Path(expand_path(required(pi, "config_source", str, "agents.pi"), cfg.home))
        if not source.is_absolute() or not source.is_dir():
            raise SbError("agents.pi.config_source 必须指向现有目录")
    elif cfg.standalone is not None and published.is_symlink():
        manifest = _store_path(published)
        marker = current / ".source"
        if marker.is_file() and marker.read_text() == manifest.name:
            return
    elif cfg.standalone is not None:
        source = home / PI_ROOT

    current.parent.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=runtime) as tmp:
        staged = Path(tmp) / "new"
        staged.mkdir()
        if manifest:
            _copy_manifest(manifest, staged)
            (staged / ".source").write_text(manifest.name)
        else:
            _copy_pi(source, staged)
        if current.exists():
            current.rename(Path(tmp) / "old")
        staged.rename(current)
