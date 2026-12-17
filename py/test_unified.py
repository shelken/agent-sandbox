import json
import os
import platform
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from sb import snapshot
from sb.config import Config
from sb.errors import SbError
from testenv import FAKE_MSB, HERE

SANDBOX = Path(__file__).parent.parent
GUEST = SANDBOX / "guest"


def env_args(call):
    head = call[: call.index("--")]
    return [head[i + 1] for i, x in enumerate(head) if x == "-e"]


def mise_platform():
    machine = platform.machine().lower()
    if machine in ("arm64", "aarch64"):
        return "aarch64-linux"
    if machine in ("x86_64", "amd64"):
        return "x86_64-linux"
    return f"{machine}-linux"


class UnifiedEnv:
    def __init__(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="sb-unified-")).resolve()
        self.home = self.tmp / "home"
        self.workspace = self.home / "workspace"
        self.project = self.workspace / "proj"
        self.project.mkdir(parents=True)
        self._git("init", "-q", str(self.project))
        self._git("-C", str(self.project), "commit", "-q", "--allow-empty", "-m", "i")
        self.xdg = self.tmp / "xdg"
        self.state = self.tmp / "msb-state.json"
        self.state.write_text(
            json.dumps(
                {
                    "vm": None, "volumes": [], "calls": [], "envs": [], "secret_envs": [], "busy": 0, "busy_rc": 0, "missing": [],
                    "sync_rc": 0, "run_rc": 0, "copy_rc": 0, "create_rc": 0,
                }
            )
        )  # fmt: skip
        bindir = self.tmp / "bin"
        bindir.mkdir()
        msb = bindir / "msb"
        msb.write_text(FAKE_MSB.format(python=sys.executable))
        msb.chmod(0o755)
        sec_run = bindir / "sec-run"
        sec_run.write_text('#!/bin/sh\nexec "$@"\n')
        sec_run.chmod(0o755)
        inherited = {k: os.environ[k] for k in ("LANG", "LC_ALL", "TMPDIR") if k in os.environ}
        self.env = {
            **inherited,
            "HOME": str(self.home),
            "XDG_CONFIG_HOME": str(self.xdg),
            "PATH": f"{bindir}:{os.environ['PATH']}",
            "PYTHONPATH": str(HERE),
            "FAKE_MSB_STATE": str(self.state),
        }

    @staticmethod
    def _git(*args):
        subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", *args], check=True, capture_output=True)

    def write_xdg_config(self, text):
        path = self.xdg / "sb" / "config.yaml"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return path

    def msb_state(self):
        return json.loads(self.state.read_text())

    def calls(self, name=None):
        calls = self.msb_state()["calls"]
        return [c for c in calls if name is None or c[0] == name]

    def sb(self, *args, cwd=None, **env):
        return subprocess.run(
            [sys.executable, "-P", "-m", "sb", *args],
            cwd=cwd or self.project,
            capture_output=True,
            text=True,
            env={**self.env, **env},
        )

    def close(self):
        shutil.rmtree(self.tmp, ignore_errors=True)


def load_config(home: Path, xdg: Path, **extra) -> Config:
    env = {"HOME": str(home), "XDG_CONFIG_HOME": str(xdg), **extra}
    return Config.load(env)


class ZeroConfigTest(unittest.TestCase):
    def setUp(self):
        self.u = UnifiedEnv()
        self.addCleanup(self.u.close)

    def test_zero_config_uses_unified_defaults_and_shared_mise_layer(self):
        r = self.u.sb("up")
        self.assertEqual(r.returncode, 0, r.stderr)

        mounts = self.u.msb_state()["vm"]["conf"]["mounts"]
        self.assertIn(f"{(self.u.home / 'workspace').resolve()}:{(self.u.home / 'workspace').resolve()}", mounts)
        self.assertFalse(any("/nix/store" in str(m) for m in mounts))

        mise = self.u.home / "Data" / "sandboxes" / "mise" / mise_platform()
        self.assertTrue((mise / "data").is_dir())
        self.assertTrue((mise / "cache").is_dir())
        self.assertIn(f"{mise.resolve()}:/opt/sandbox-mise:rw", mounts)

        publish = self.u.home / "Data" / "sandboxes" / "config"
        self.assertIn(f"{publish.resolve()}:/run/sandbox-config:ro,stat-virt=relaxed", mounts)
        current = publish / "current"
        self.assertTrue(current.is_symlink())
        self.assertTrue(os.readlink(current).startswith("v-"))
        self.assertTrue((current / "runtime" / "launcher.sh").stat().st_mode & stat.S_IXUSR)

        msb_home = self.u.home / "Data" / "sandboxes" / "msb"
        msb_config = msb_home / "microsandbox-config.json"
        data = json.loads(msb_config.read_text())
        self.assertEqual(data["version"], 1)
        self.assertEqual(data["home"], str(msb_home))
        self.assertEqual(data["paths"]["cache"], str(self.u.home / ".cache" / "microsandbox"))
        self.assertTrue(data["sandbox_defaults"]["disable_metrics_sample"])
        envs = self.u.msb_state()["envs"]
        self.assertTrue(envs)
        for env in envs:
            self.assertEqual(env, {"MSB_HOME": str(msb_home), "MSB_CONFIG_PATH": str(msb_config)})


class UnifiedConfigYamlTest(unittest.TestCase):
    def setUp(self):
        self.u = UnifiedEnv()
        self.addCleanup(self.u.close)

    def write_enhanced_config(self):
        token = self.u.home / "secret-token"
        token.write_text("gh-secret\n")
        icache = self.u.home / "icache.toml"
        icache.write_text(
            '[settings.url_replacements]\n"regex:^https://github\\\\\\\\.com/(.+)" = "https://mirror.example/github.com/$1"\n'
        )
        (self.u.home / "npmrc").write_text("registry=https://mirror.example/registry.npmjs.org\n")
        marker = self.u.tmp / "snap-marker"
        snap = self.u.home / "snap.sh"
        snap.write_text(f"#!/bin/sh\necho took > {marker}\n")
        snap.chmod(0o755)
        declared = self.u.home / "declared" / "tool.sh"
        declared.parent.mkdir(parents=True)
        declared.write_text("#!/bin/sh\necho hi\n")
        declared.chmod(0o755)
        agent_gh = self.u.home / "declared" / "agent-gh"
        agent_gh.write_text("#!/bin/sh\necho gh\n")
        agent_gh.chmod(0o755)
        self.marker = marker
        return self.u.write_xdg_config(
            "image: custom-image\n"
            "cpus: 3\n"
            "memory: 6G\n"
            "mount_roots:\n"
            "  - ~/workspace\n"
            "mount_nix_store: true\n"
            "host_credentials: true\n"
            "host_secret_files:\n"
            "  GITHUB_TOKEN: ~/secret-token\n"
            "mise:\n"
            "  host_dir: ~/Data/sandboxes/mise/custom-linux\n"
            "  guest_mount: /opt/sandbox-mise\n"
            "  url_replacements_file: ~/icache.toml\n"
            "npm_rc_file: ~/npmrc\n"
            "snapshot_cmd:\n"
            f"  - {snap}\n"
            "delegate:\n"
            "  default_node: worker-1\n"
            "  nodes:\n"
            "    - worker-1\n"
            "  root_dir: ~/Code/.delegate\n"
            "host_commands:\n"
            "  docker: 沙箱内禁用 docker\n"
            "guest_env:\n"
            "  FOO: bar\n"
            "tools:\n"
            '  node: "22"\n'
            "declared_files:\n"
            "  .config/custom/tool.sh: ~/declared/tool.sh\n"
            "  bin/agent-gh: ~/declared/agent-gh\n"
        )

    def test_unified_config_enables_all_optional_enhancements(self):
        self.write_enhanced_config()
        r = self.u.sb("up")
        self.assertEqual(r.returncode, 0, r.stderr)

        st = self.u.msb_state()
        conf = st["vm"]["conf"]
        self.assertEqual((conf["image"], conf["cpus"], conf["memory"]), ("custom-image", 3, "6G"))
        self.assertIn("/nix/store:/nix/store:ro,stat-virt=relaxed", conf["mounts"])
        mise = self.u.home / "Data" / "sandboxes" / "mise" / "custom-linux"
        self.assertTrue((mise / "data").is_dir())
        self.assertTrue((mise / "cache").is_dir())
        self.assertIn(f"{mise.resolve()}:/opt/sandbox-mise:rw", conf["mounts"])

        secrets = [(cmd, val) for cmd, val in st["secret_envs"] if cmd == "create"]
        self.assertEqual({val for _, val in secrets}, {"gh-secret"})

        publish = self.u.home / "Data" / "sandboxes" / "config"
        current = publish / "current"
        self.assertTrue(current.is_symlink())
        self.assertIn(f"{publish.resolve()}:/run/sandbox-config:ro,stat-virt=relaxed", conf["mounts"])

        stub = current / "bin" / "docker"
        self.assertTrue(stub.stat().st_mode & stat.S_IXUSR)
        self.assertIn("禁用", stub.read_text())
        self.assertIn("docker", stub.read_text())
        agent_gh = current / "bin" / "agent-gh"
        self.assertEqual(agent_gh.stat().st_mode & 0o777, 0o755)
        self.assertIn("echo gh", agent_gh.read_text())
        guest_env = (current / "guest-env.sh").read_text()
        self.assertIn("export FOO=bar", guest_env)
        self.assertIn("export HOME=/root", guest_env)
        self.assertIn('export XDG_DATA_HOME="$SB_DATA_DIR/xdg/data"', guest_env)
        self.assertIn('export MISE_CACHE_DIR="$XDG_CACHE_HOME/mise"', guest_env)
        self.assertIn(
            'export PATH="$MISE_SHIMS_DIR:$SB_CONFIG_DIR/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin${PATH:+:$PATH}"',
            guest_env,
        )
        toml = (current / "mise.toml").read_text()
        self.assertIn('"node" = "22"', toml)
        declared = current / ".config" / "custom" / "tool.sh"
        self.assertTrue(declared.stat().st_mode & stat.S_IXUSR)
        declared_paths = (current / "declared-paths").read_text().splitlines()
        self.assertIn(".config/custom/tool.sh", declared_paths)
        self.assertNotIn("bin/agent-gh", declared_paths)
        self.assertFalse(any(p.startswith("bin/") for p in declared_paths))
        self.assertNotIn(".config", (current / "writable-roots").read_text().splitlines())

        old_fp = st["vm"]["labels"]["ceiling_fingerprint"]
        r = self.u.sb("run", "true")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue(self.marker.is_file())
        launcher = [c for c in self.u.calls("exec") if "--" in c and c[-1] == "true"][-1]
        args = env_args(launcher)
        self.assertIn("NPM_CONFIG_REGISTRY=https://mirror.example/registry.npmjs.org", args)
        self.assertTrue(any(a.startswith("MISE_URL_REPLACEMENTS=") for a in args))

        effective = load_config(self.u.home, self.u.xdg)
        self.assertEqual(effective.delegate_default_node, "worker-1")
        self.assertEqual(effective.delegate_nodes, ("worker-1",))
        self.assertEqual(effective.delegate_root_dir, str(self.u.home / "Code" / ".delegate"))

        self.u.write_xdg_config(
            "mount_roots:\n  - ~/workspace\n"
        )
        r = self.u.sb("up")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("正在重建", r.stderr)
        st = self.u.msb_state()
        self.assertNotEqual(st["vm"]["labels"]["ceiling_fingerprint"], old_fp)
        self.assertFalse(any("/nix/store" in str(m) for m in st["vm"]["conf"]["mounts"]))

    def test_sb_config_path_is_loaded_and_missing_path_is_explicit(self):
        alt = self.u.tmp / "alt.yaml"
        alt.write_text("cpus: 5\nmount_roots:\n  - ~/workspace\n")
        r = self.u.sb("up", SB_CONFIG=str(alt))
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.u.msb_state()["vm"]["conf"]["cpus"], 5)

        r = self.u.sb("up", SB_CONFIG=str(self.u.tmp / "missing.yaml"))
        self.assertEqual(r.returncode, 1)
        self.assertIn("找不到 SB_CONFIG 指定的配置文件", r.stderr)

    def test_project_outside_mount_roots_guides_to_config_file(self):
        (self.u.home / "elsewhere").mkdir()
        r = self.u.sb("plan", cwd=self.u.home / "elsewhere")
        self.assertEqual(r.returncode, 1)
        self.assertIn("超出沙箱能力上限", r.stderr)
        self.assertIn(str(self.u.home / "workspace"), r.stderr)
        self.assertIn("~/.config/sb/config.yaml", r.stderr)

    def test_volume_partial_override_falls_back_to_defaults(self):
        cases = [
            ("volume:\n  size: \"16G\"\n", ("sb-main-data", "16G")),
            ("volume:\n  name: custom\n", ("custom", "8G")),
            ("volume:\n  name: full\n  size: 32G\n", ("full", "32G")),
        ]
        for text, expected in cases:
            with self.subTest(text=text):
                self.u.write_xdg_config(text)
                cfg = load_config(self.u.home, self.u.xdg)
                self.assertEqual((cfg.ceiling.volume_name, cfg.ceiling.volume_size), expected)

    def test_sync_refreshes_snapshot_while_vm_is_running(self):
        r = self.u.sb("up")
        self.assertEqual(r.returncode, 0, r.stderr)
        current = self.u.home / "Data" / "sandboxes" / "config" / "current"
        self.assertNotIn('"node"', (current / "mise.toml").read_text())

        self.u.write_xdg_config('tools:\n  node: "20"\n')
        r = self.u.sb("sync")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn('"node" = "20"', (current / "mise.toml").read_text())
        syncs = [c for c in self.u.calls("exec") if "/run/sandbox-config/current/runtime/sync-guest.sh" in c]
        self.assertTrue(syncs)


class SnapshotTest(unittest.TestCase):
    def setUp(self):
        self.u = UnifiedEnv()
        self.addCleanup(self.u.close)

    def test_snapshot_publishes_whitelisted_agent_config_and_is_idempotent(self):
        agent = self.u.home / ".pi" / "agent"
        (agent / "skills").mkdir(parents=True)
        (agent / "settings.json").write_text('{"a": 1}\n')
        (agent / "auth.json").write_text("SECRET\n")
        (agent / "sessions").mkdir()
        (agent / "sessions" / "s.json").write_text("session\n")
        (agent / "skills" / "run.sh").write_text("#!/bin/sh\necho hi\n")
        (agent / "skills" / "run.sh").chmod(0o755)
        (agent / "skills" / "note.txt").write_text("note\n")
        (agent / "skills" / "leak.key").write_text("key\n")
        (agent / "skills" / ".env").write_text("X=1\n")

        cfg = load_config(self.u.home, self.u.xdg)
        publish = self.u.home / "Data" / "sandboxes" / "config"
        self.assertEqual(snapshot.ensure_published(cfg), str(publish))
        current = publish / "current"
        first = os.readlink(current)
        self.assertRegex(first, r"^v-[0-9a-f]{16}$")
        self.assertEqual((current / ".pi" / "agent" / "settings.json").read_text(), '{"a": 1}\n')
        exec_script = current / ".pi" / "agent" / "skills" / "run.sh"
        self.assertEqual(exec_script.stat().st_mode & 0o777, 0o755)
        self.assertEqual((current / ".pi" / "agent" / "skills" / "note.txt").stat().st_mode & 0o777, 0o644)
        for hidden in ("auth.json", "sessions", "skills/leak.key", "skills/.env"):
            self.assertFalse((current / ".pi" / "agent" / hidden).exists(), hidden)
        declared = (current / "declared-paths").read_text().splitlines()
        self.assertIn(".pi/agent/settings.json", declared)
        self.assertIn(".pi/agent/skills", declared)
        self.assertIn(".pi", (current / "writable-roots").read_text().splitlines())

        version_dir = publish / first
        before_stat = version_dir.stat()
        before_names = sorted(os.listdir(publish))
        self.assertEqual(snapshot.ensure_published(cfg), str(publish))
        after_stat = version_dir.stat()
        self.assertEqual(os.readlink(current), first)
        self.assertEqual((before_stat.st_ino, before_stat.st_mtime_ns), (after_stat.st_ino, after_stat.st_mtime_ns))
        self.assertEqual(sorted(os.listdir(publish)), before_names)

        (agent / "settings.json").write_text('{"a": 2}\n')
        snapshot.ensure_published(cfg)
        second = os.readlink(current)
        self.assertNotEqual(second, first)
        self.assertRegex(second, r"^v-[0-9a-f]{16}$")
        self.assertTrue(version_dir.is_dir())
        self.assertEqual((publish / second / ".pi" / "agent" / "settings.json").read_text(), '{"a": 2}\n')

    def test_mount_nix_store_with_external_publish_dir_is_zero_copy(self):
        home = self.u.tmp / "home2"
        external = home / ".config" / "sandbox"
        (external / "current").mkdir(parents=True)
        xdg = home / ".config"
        (xdg / "sb").mkdir(parents=True)
        (xdg / "sb" / "config.yaml").write_text("mount_nix_store: true\n")
        cfg = load_config(home, xdg)
        self.assertTrue(cfg.external_publish)
        self.assertEqual(cfg.publish_dir, str(external))
        self.assertEqual(snapshot.ensure_published(cfg), str(external))
        self.assertEqual(os.listdir(external), ["current"])

        explicit = home / "explicit-config"
        (explicit / "current").mkdir(parents=True)
        (xdg / "sb" / "config.yaml").write_text(f"mount_nix_store: true\npublish_dir: {explicit}\n")
        cfg = load_config(home, xdg)
        self.assertTrue(cfg.external_publish)
        self.assertEqual(cfg.publish_dir, str(explicit))
        self.assertEqual(snapshot.ensure_published(cfg), str(explicit))
        self.assertEqual(os.listdir(explicit), ["current"])

        (explicit / "current").rmdir()
        with self.assertRaisesRegex(Exception, "沙箱配置尚未发布"):
            snapshot.ensure_published(cfg)

    def test_guest_env_and_layout_accept_declared_paths_and_pi(self):
        agent = self.u.home / ".pi" / "agent"
        (agent / "skills").mkdir(parents=True)
        (agent / "settings.json").write_text('{"a": 1}\n')
        (agent / "skills" / "run.sh").write_text("#!/bin/sh\necho hi\n")
        (agent / "skills" / "run.sh").chmod(0o755)
        tool = self.u.home / "declared" / "tool.sh"
        tool.parent.mkdir(parents=True)
        tool.write_text("#!/bin/sh\necho tool\n")
        tool.chmod(0o755)
        agent_gh = self.u.home / "declared" / "agent-gh"
        agent_gh.write_text("#!/bin/sh\necho gh\n")
        agent_gh.chmod(0o755)

        publish = self.u.tmp / "pub"
        data = self.u.tmp / "guest-data"
        contexts = self.u.tmp / "guest-contexts"
        self.u.write_xdg_config(
            json.dumps(
                {
                    "publish_dir": str(publish),
                    "guest": {"config_mount": str(publish), "contexts_dir": str(contexts), "data_dir": str(data)},
                    "declared_files": {".config/custom/tool.sh": str(tool), "bin/agent-gh": str(agent_gh)},
                }
            )
        )
        cfg = load_config(self.u.home, self.u.xdg)
        self.assertEqual(snapshot.ensure_published(cfg), str(publish))
        version_real = (publish / "current").resolve()

        script = (
            "set -euo pipefail\n"
            'source "$1"\n'
            'source "$2"\n'
            "prepare_declared_layout 0\n"
            "printf '%s\\n' \"${LAYOUT_ARGS[@]}\"\n"
        )
        r = subprocess.run(
            ["bash", "-c", script, "x", str(publish / "current" / "guest-env.sh"), str(GUEST / "layout.sh")],
            capture_output=True,
            text=True,
            env={"PATH": os.environ["PATH"]},
        )
        self.assertEqual(r.returncode, 0, r.stderr)
        lines = r.stdout.splitlines()

        def has_triple(first, second, third):
            return any(lines[i : i + 3] == [first, second, third] for i in range(len(lines) - 2))

        self.assertTrue(has_triple("--ro-bind", f"{version_real}/.config/custom/tool.sh", f"{data}/xdg/config/custom/tool.sh"))
        self.assertTrue(has_triple("--ro-bind", f"{version_real}/.pi/agent/settings.json", "/root/.pi/agent/settings.json"))
        self.assertTrue(has_triple("--ro-bind", f"{version_real}/.pi/agent/skills", "/root/.pi/agent/skills"))
        self.assertTrue(has_triple("--bind", f"{data}/home/.pi", "/root/.pi"))
        self.assertFalse(any("bin/agent-gh" in line for line in lines))
        for d in ("mise", "xdg/data/mise", "xdg/cache/mise", "xdg/config/mise", "xdg/state/mise", "xdg/data/mise/shims"):
            self.assertTrue((data / d).is_dir(), d)

    def test_snapshot_rejects_invalid_writable_roots_declared_paths_env_and_commands(self):
        host_file = self.u.tmp / "host-file"
        host_file.write_text("x\n")
        cases = [
            ({"writable_roots": [".config"]}, "writable_roots 不合法"),
            ({"writable_roots": ["/abs"]}, "writable_roots 不合法"),
            ({"writable_roots": ["foo/"]}, "writable_roots 不合法"),
            ({"writable_roots": ["foo/../bar"]}, "writable_roots 不合法"),
            ({"declared_files": {"foo/bar": str(host_file)}}, "declared-paths 条目 foo/bar"),
            ({"guest_env": {"A-B": "x"}}, "guest_env 变量名不合法"),
            ({"host_commands": {"a/b": "x"}}, "host_commands 命令名不合法"),
            ({"host_commands": {"..": "x"}}, "host_commands 命令名不合法"),
        ]
        for payload, message in cases:
            with self.subTest(payload=payload):
                self.u.write_xdg_config(json.dumps(payload))
                cfg = load_config(self.u.home, self.u.xdg)
                with self.assertRaisesRegex(SbError, message):
                    snapshot.ensure_published(cfg)


class GuestScriptContractTest(unittest.TestCase):
    def test_guest_scripts_parse_and_launcher_loads_standalone_helpers(self):
        scripts = sorted(GUEST.glob("*.sh"))
        self.assertTrue(scripts)
        for script in scripts:
            with self.subTest(script=script.name):
                r = subprocess.run(["bash", "-n", str(script)], capture_output=True, text=True)
                self.assertEqual(r.returncode, 0, r.stderr)

        env = {k: v for k, v in os.environ.items() if k != "SB_CONFIG_DIR"}
        scratch = Path(tempfile.mkdtemp(prefix="sb-ctx-"))
        env["SB_CONTEXTS_DIR"] = str(scratch)
        env["SB_DATA_DIR"] = str(scratch / "data")
        try:
            r = subprocess.run(["bash", str(GUEST / "launcher.sh")], capture_output=True, text=True, env=env)
        finally:
            shutil.rmtree(scratch, ignore_errors=True)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("参数不足", r.stderr)
        self.assertNotIn("unbound variable", r.stderr)

    def test_launcher_uses_optional_nix_store_bind(self):
        text = (GUEST / "launcher.sh").read_text()
        self.assertIn("--ro-bind-try /nix/store /nix/store", text)
        self.assertNotIn("--ro-bind /nix/store /nix/store", text)


if __name__ == "__main__":
    unittest.main()
