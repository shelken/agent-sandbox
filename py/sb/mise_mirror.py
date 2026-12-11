from __future__ import annotations

import json
import tomllib

from .config import Config
from .errors import SbError


def _mise_env_args(path: str) -> list[str]:
    if not path:
        return []
    try:
        with open(path, "rb") as f:
            rules = tomllib.load(f)["settings"]["url_replacements"]
    except FileNotFoundError:
        return []
    except (OSError, tomllib.TOMLDecodeError, KeyError) as e:
        raise SbError(f"读不到 mise 下载改写规则（{path}）：{e}") from e
    return ["-e", "MISE_URL_REPLACEMENTS=" + json.dumps(rules, ensure_ascii=False)]


def _npm_env_args(path: str) -> list[str]:
    if not path:
        return []
    try:
        with open(path, encoding="utf-8") as f:
            lines = f.read().splitlines()
    except FileNotFoundError:
        return []
    except OSError as e:
        raise SbError(f"读不到 npm 镜像配置（{path}）：{e}") from e
    for line in lines:
        stripped = line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        key, sep, value = stripped.partition("=")
        if sep and key.strip() == "registry" and value.strip():
            return ["-e", f"NPM_CONFIG_REGISTRY={value.strip()}"]
    return []


def exec_env_args(cfg: Config) -> list[str]:
    return [*_mise_env_args(cfg.mise_url_replacements_file), *_npm_env_args(cfg.npm_rc_file)]
