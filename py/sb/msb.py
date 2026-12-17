from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from typing import Any

from .config import Config
from .errors import SbError


def _resolve_executable(name: str, extra_dirs: tuple[str, ...]) -> str | None:
    found = shutil.which(name)
    if found:
        return found
    for directory in extra_dirs:
        if not directory:
            continue
        candidate = os.path.join(directory, name)
        if os.path.isfile(candidate) and os.access(candidate, os.X_OK):
            return candidate
    return None


class Msb:
    def __init__(self, cfg: Config):
        self._cfg = cfg
        self._bin: str | None = None

    def _ensure_config(self) -> None:
        path = self._cfg.msb_env["MSB_CONFIG_PATH"]
        if self._cfg.msb_config or os.path.isfile(path):
            return
        directory = os.path.dirname(path)
        os.makedirs(directory, exist_ok=True)
        conf = {
            "version": 1,
            "home": self._cfg.msb_home,
            "paths": {"cache": os.path.join(self._cfg.home, ".cache", "microsandbox")},
            "sandbox_defaults": {"disable_metrics_sample": True},
        }
        fd, tmp = tempfile.mkstemp(prefix=".microsandbox-config.", suffix=".tmp", dir=directory)
        try:
            with os.fdopen(fd, "w", encoding="utf-8") as f:
                json.dump(conf, f, ensure_ascii=False, indent=2)
            os.replace(tmp, path)
        finally:
            if os.path.exists(tmp):
                os.unlink(tmp)

    def _find(self) -> str | None:
        extra = (os.path.join(self._cfg.home, ".local", "share", "mise", "shims"),) if self._cfg.home else ()
        return _resolve_executable("msb", extra)

    @property
    def bin(self) -> str:
        if self._bin is None:
            found = self._find()
            if not found:
                raise SbError("找不到 msb，请执行 mise use -g microsandbox")
            self._bin = found
        return self._bin

    def ensure_installed(self) -> None:
        if self._find() or not self._cfg.runtime_dir:
            return
        mise = shutil.which("mise")
        if not sys.stdin.isatty() or not sys.stderr.isatty() or not mise:
            raise SbError("找不到 msb，请执行 mise use -g microsandbox")
        print("缺少 msb，执行 mise use -g microsandbox 安装？[y/N] ", end="", file=sys.stderr, flush=True)
        if sys.stdin.readline().strip().lower() not in ("y", "yes"):
            raise SbError("已取消，未安装 microsandbox")
        if subprocess.run([mise, "use", "-g", "microsandbox"], cwd=self._cfg.home, stdout=sys.stderr).returncode != 0:
            raise SbError("安装 microsandbox 失败")
        r = subprocess.run([mise, "which", "msb"], capture_output=True, text=True)
        found = r.stdout.strip() if r.returncode == 0 else ""
        if not found:
            raise SbError("安装 microsandbox 失败")
        self._bin = found

    def run(self, *args: str, to_stderr: bool = False) -> int:
        cmd = [self.bin, *args]
        env = self._cfg.msb_env
        if args[0] != "doctor":
            self._ensure_config()
        elif not self._cfg.msb_config and not os.path.isfile(env["MSB_CONFIG_PATH"]):
            env = dict(env)
            env.pop("MSB_CONFIG_PATH")
        if args[0] in ("create", "start") and self._cfg.host_credentials:
            env = {**env, **self._host_secrets()}
            user = os.environ.get("USER", "")
            extra = tuple(
                d
                for d in (
                    os.path.join(self._cfg.home, ".nix-profile", "bin") if self._cfg.home else "",
                    f"/etc/profiles/per-user/{user}/bin" if user else "",
                )
                if d
            )
            sec_run = _resolve_executable("sec-run", extra)
            if sec_run:
                cmd = [sec_run, *cmd]
        rc = subprocess.run(cmd, stdout=sys.stderr if to_stderr else None, env=env).returncode
        # EXTERNAL: subprocess 对被信号杀死的进程返回负数，按 shell 惯例折算 128+信号号
        return 128 - rc if rc < 0 else rc

    def _host_secrets(self) -> dict[str, str]:
        secrets = {}
        for name, path in self._cfg.host_secret_files.items():
            try:
                with open(path, encoding="utf-8") as f:
                    secrets[name] = f.read().strip()
            except OSError as e:
                raise SbError(f"读不到宿主凭据 {name}（{path}）：{e.strerror}") from e
        return secrets

    def capture(self, *args: str) -> subprocess.CompletedProcess[str]:
        env = dict(self._cfg.msb_env)
        if not self._cfg.msb_config and not os.path.isfile(env["MSB_CONFIG_PATH"]):
            env.pop("MSB_CONFIG_PATH")
        return subprocess.run([self.bin, *args], capture_output=True, text=True, env=env)

    def inspect(self, name: str) -> dict[str, Any] | None:
        r = self.capture("inspect", name, "--format", "json")
        if r.returncode != 0:
            return None
        try:
            return json.loads(r.stdout)
        except json.JSONDecodeError:
            return None

    def must(self, *args: str, to_stderr: bool = False) -> None:
        rc = self.run(*args, to_stderr=to_stderr)
        if rc != 0:
            raise SbError(f"msb {args[0]} 失败 (退出码 {rc})")

    def status(self, name: str) -> str:
        return (self.inspect(name) or {}).get("status") or ""

    def wait_running(self, name: str, attempts: int = 30) -> None:
        for _ in range(attempts):
            if self.status(name) == "Running":
                return
            time.sleep(0.5)
        raise SbError(f"等待 VM {name} 达到 Running 状态超时")
