import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from sb import snapshot
from sb.config import Config
from testenv import FAKE_MSB, HERE

GUEST_DIR = Path(__file__).parent.parent / "guest"


def env_args(call):
    head = call[: call.index("--")]
    return [head[i + 1] for i, x in enumerate(head) if x == "-e"]


class TestEnv:
    def __init__(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="sb-u-")).resolve()
        self.home = self.tmp / "home"
        self.project = self.home / "workspace" / "proj"
        self.project.mkdir(parents=True)
        self.xdg = self.tmp / "xdg"
        self.state_file = self.tmp / "state.json"
        self.state_file.write_text(
            json.dumps(
                {
                    "vm": None,
                    "volumes": [],
                    "calls": [],
                    "envs": [],
                    "secret_envs": [],
                    "busy": 0,
                    "busy_rc": 0,
                    "missing": [],
                    "sync_rc": 0,
                    "run_rc": 0,
                    "copy_rc": 0,
                    "create_rc": 0,
                }
            )
        )
        bindir = self.tmp / "bin"
        bindir.mkdir()
        fake_msb = bindir / "msb"
        fake_msb.write_text(FAKE_MSB.format(python=sys.executable))
        fake_msb.chmod(0o755)
        inherited = {key: os.environ[key] for key in ("LANG", "LC_ALL", "TMPDIR") if key in os.environ}
        self.env = {
            "HOME": str(self.home),
            "XDG_CONFIG_HOME": str(self.xdg),
            "PATH": f"{bindir}:{os.environ['PATH']}",
            "PYTHONPATH": str(HERE),
            "FAKE_MSB_STATE": str(self.state_file),
            **inherited,
        }

    def write_config(self, text):
        path = self.xdg / "sb" / "config.yaml"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return path

    def cfg(self):
        return Config.load(self.env)

    def state(self):
        return json.loads(self.state_file.read_text())

    def sb(self, *args, **env):
        return subprocess.run(
            [sys.executable, "-P", "-m", "sb", *args],
            cwd=self.project,
            capture_output=True,
            text=True,
            env={**self.env, **env},
        )


class UnifiedTest(unittest.TestCase):
    def setUp(self):
        self.test_env = TestEnv()
        self.addCleanup(shutil.rmtree, self.test_env.tmp, ignore_errors=True)

    def test_zero_config_defaults_and_shared_mise(self):
        env = self.test_env
        result = env.sb("up")
        self.assertEqual(result.returncode, 0, result.stderr)

        state = env.state()
        mounts = state["vm"]["conf"]["mounts"]
        mise_dir = Path(env.cfg().mise_host_dir)
        publish_dir = env.home / "Data" / "sandboxes" / "config"

        workspace = env.home / "workspace"
        self.assertIn(f"{workspace}:{workspace}", mounts)
        self.assertFalse(any("/nix/store" in str(mount) for mount in mounts))
        self.assertTrue((mise_dir / "data").is_dir())
        self.assertTrue((mise_dir / "cache").is_dir())
        self.assertIn(f"{mise_dir.resolve()}:/opt/sandbox-mise:rw", mounts)
        self.assertIn(f"{publish_dir.resolve()}:/run/sandbox-config:ro,stat-virt=relaxed", mounts)

        current = publish_dir / "current"
        self.assertTrue(current.is_symlink())
        self.assertTrue(os.readlink(current).startswith("v-"))
        launcher = current / "runtime" / "launcher.sh"
        self.assertTrue(launcher.stat().st_mode & 0o111)

        msb_home = env.home / "Data" / "sandboxes" / "msb"
        msb_config = msb_home / "microsandbox-config.json"
        config_data = json.loads(msb_config.read_text())
        self.assertEqual(config_data["version"], 1)
        self.assertEqual(config_data["home"], str(msb_home))
        self.assertEqual(config_data["paths"]["cache"], str(env.home / ".cache" / "microsandbox"))
        self.assertTrue(config_data["sandbox_defaults"]["disable_metrics_sample"])

        expected_env = {"MSB_HOME": str(msb_home), "MSB_CONFIG_PATH": str(msb_config)}
        self.assertTrue(state["envs"])
        self.assertTrue(all(recorded == expected_env for recorded in state["envs"]))

    def test_unified_yaml_enhancements_and_rebuild(self):
        env = self.test_env
        home, tmp = env.home, env.tmp
        (home / ".config" / "sandbox" / "current").mkdir(parents=True)
        (home / "secret-token").write_text("gh-secret\n")
        (home / "icache.toml").write_text(
            "[settings.url_replacements]\n"
            "'regex:^https://github\\.com/(.+)' = \"https://mirror.example/github.com/$1\"\n"
        )
        (home / "npmrc").write_text("registry=https://mirror.example/registry.npmjs.org\n")
        snapshot_marker = tmp / "snap-marker"
        snapshot_script = home / "snap.sh"
        snapshot_script.write_text(f"#!/bin/sh\necho took > {snapshot_marker}\n")
        snapshot_script.chmod(0o755)

        env.write_config(
            "image: custom-image\n"
            "cpus: 3\n"
            "memory: 6G\n"
            "mount_nix_store: true\n"
            "host_credentials: true\n"
            "host_secret_files:\n"
            "  GITHUB_TOKEN: ~/secret-token\n"
            "mise:\n"
            "  url_replacements_file: ~/icache.toml\n"
            "npm_rc_file: ~/npmrc\n"
            "snapshot_cmd:\n"
            f"  - {snapshot_script}\n"
            "delegate:\n"
            "  default_node: worker-1\n"
            "  nodes: [worker-1]\n"
            "  root_dir: ~/Code/.delegate\n"
        )
        Path(env.cfg().mise_host_dir).mkdir(parents=True)

        result = env.sb("up")
        self.assertEqual(result.returncode, 0, result.stderr)
        state = env.state()
        conf = state["vm"]["conf"]
        external_publish = home / ".config" / "sandbox"

        self.assertEqual((conf["image"], conf["cpus"], conf["memory"]), ("custom-image", 3, "6G"))
        self.assertIn("/nix/store:/nix/store:ro,stat-virt=relaxed", conf["mounts"])
        self.assertIn(f"{external_publish.resolve()}:/run/sandbox-config:ro,stat-virt=relaxed", conf["mounts"])
        self.assertEqual(os.listdir(external_publish), ["current"])
        create_secrets = {value for command, value in state["secret_envs"] if command == "create"}
        self.assertEqual(create_secrets, {"gh-secret"})

        fingerprint = state["vm"]["labels"]["ceiling_fingerprint"]
        result = env.sb("run", "true")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(snapshot_marker.is_file())
        launcher_call = [call for call in env.state()["calls"] if call[0] == "exec" and call[-1] == "true"][-1]
        extra_args = env_args(launcher_call)
        self.assertIn("NPM_CONFIG_REGISTRY=https://mirror.example/registry.npmjs.org", extra_args)
        self.assertTrue(any(arg.startswith("MISE_URL_REPLACEMENTS=") for arg in extra_args))

        cfg = env.cfg()
        self.assertEqual(cfg.delegate_default_node, "worker-1")
        self.assertEqual(cfg.delegate_nodes, ("worker-1",))
        self.assertEqual(cfg.delegate_root_dir, str(home / "Code" / ".delegate"))

        env.write_config("mount_roots:\n  - ~/workspace\n")
        result = env.sb("up")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("正在重建", result.stderr)
        state = env.state()
        self.assertNotEqual(state["vm"]["labels"]["ceiling_fingerprint"], fingerprint)
        self.assertFalse(any("/nix/store" in str(mount) for mount in state["vm"]["conf"]["mounts"]))

        alt_config = tmp / "alt.yaml"
        alt_config.write_text("cpus: 5\n")
        result = env.sb("up", SB_CONFIG=str(alt_config))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(env.state()["vm"]["conf"]["cpus"], 5)

        result = env.sb("up", SB_CONFIG=str(tmp / "missing.yaml"))
        self.assertEqual(result.returncode, 1)
        self.assertIn("找不到 SB_CONFIG 指定的配置文件", result.stderr)

    def test_snapshot_permissions_filtering_idempotency_and_layout(self):
        env = self.test_env
        home, tmp = env.home, env.tmp
        agent_dir = home / ".pi" / "agent"
        (agent_dir / "skills").mkdir(parents=True)
        (agent_dir / "settings.json").write_text('{"a": 1}\n')
        run_script = agent_dir / "skills" / "run.sh"
        run_script.write_text("#!/bin/sh\necho hi\n")
        run_script.chmod(0o755)
        (agent_dir / "auth.json").write_text("SECRET\n")
        (agent_dir / "sessions").mkdir()
        (agent_dir / "sessions" / "s.json").write_text("x\n")
        (agent_dir / "skills" / "leak.key").write_text("k\n")

        publish_dir = home / "Data" / "sandboxes" / "config"
        data_dir = tmp / "data"
        guest_config = {"config_mount": str(publish_dir), "contexts_dir": str(tmp / "ctx"), "data_dir": str(data_dir)}
        env.write_config(json.dumps({"guest": guest_config}))
        cfg = env.cfg()

        self.assertEqual(snapshot.ensure_published(cfg), str(publish_dir))
        current = publish_dir / "current"
        first_version = os.readlink(current)
        self.assertRegex(first_version, r"^v-[0-9a-f]{16}$")
        settings_file = current / ".pi" / "agent" / "settings.json"
        self.assertEqual(settings_file.stat().st_mode & 0o777, 0o644)
        self.assertEqual((current / ".pi" / "agent" / "skills" / "run.sh").stat().st_mode & 0o777, 0o755)
        for hidden in ("auth.json", "sessions", "skills/leak.key"):
            self.assertFalse((current / ".pi" / "agent" / hidden).exists())
        declared = (current / "declared-paths").read_text().splitlines()
        self.assertEqual(declared, [".pi/agent/settings.json", ".pi/agent/skills"])
        self.assertEqual((current / "writable-roots").read_text(), ".pi\n")

        version_dir = publish_dir / first_version
        before_stat = version_dir.stat()
        before_names = sorted(os.listdir(publish_dir))
        snapshot.ensure_published(cfg)
        after_stat = version_dir.stat()
        self.assertEqual((before_stat.st_ino, before_stat.st_mtime_ns), (after_stat.st_ino, after_stat.st_mtime_ns))
        self.assertEqual(os.readlink(current), first_version)
        self.assertEqual(sorted(os.listdir(publish_dir)), before_names)

        (agent_dir / "settings.json").write_text('{"a": 2}\n')
        snapshot.ensure_published(cfg)
        second_version = os.readlink(current)
        self.assertNotEqual(second_version, first_version)
        self.assertTrue(version_dir.is_dir())
        updated_settings = publish_dir / second_version / ".pi" / "agent" / "settings.json"
        self.assertEqual(updated_settings.read_text(), '{"a": 2}\n')

        layout_script = (
            "set -euo pipefail\n"
            'source "$1"\n'
            'source "$2"\n'
            "prepare_declared_layout 0\n"
            'printf "%s\\n" "${LAYOUT_ARGS[@]}"\n'
        )
        layout_run = subprocess.run(
            ["bash", "-c", layout_script, "x", str(current / "guest-env.sh"), str(GUEST_DIR / "layout.sh")],
            capture_output=True,
            text=True,
            env={"PATH": os.environ["PATH"]},
        )
        self.assertEqual(layout_run.returncode, 0, layout_run.stderr)
        layout_lines = layout_run.stdout.splitlines()

        def has_triple(first, second, third):
            return any(layout_lines[i : i + 3] == [first, second, third] for i in range(len(layout_lines) - 2))

        settings_backing = f"{current.resolve()}/.pi/agent/settings.json"
        self.assertTrue(has_triple("--ro-bind", settings_backing, "/root/.pi/agent/settings.json"))
        self.assertTrue(has_triple("--bind", f"{data_dir}/home/.pi", "/root/.pi"))

        env.write_config(json.dumps({"guest": guest_config, "tools": {"node": "20"}}))
        sync_result = env.sb("sync")
        self.assertEqual(sync_result.returncode, 0, sync_result.stderr)
        self.assertIn('"node" = "20"', (current / "mise.toml").read_text())
        sync_calls = [
            call
            for call in env.state()["calls"]
            if call[0] == "exec" and any("sync-guest.sh" in str(arg) for arg in call)
        ]
        self.assertTrue(sync_calls)

    def test_guest_launcher_standalone_and_optional_nix_store(self):
        for script in sorted(GUEST_DIR.glob("*.sh")):
            result = subprocess.run(["bash", "-n", str(script)], capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)

        env = {key: value for key, value in os.environ.items() if key != "SB_CONFIG_DIR"}
        scratch = Path(tempfile.mkdtemp(prefix="sb-ctx-"))
        self.addCleanup(shutil.rmtree, scratch, ignore_errors=True)
        env.update(SB_CONTEXTS_DIR=str(scratch), SB_DATA_DIR=str(scratch / "data"))
        result = subprocess.run(["bash", str(GUEST_DIR / "launcher.sh")], capture_output=True, text=True, env=env)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("参数不足", result.stderr)
        self.assertNotIn("unbound variable", result.stderr)

        launcher_text = (GUEST_DIR / "launcher.sh").read_text()
        self.assertIn("--ro-bind-try /nix/store /nix/store", launcher_text)
        self.assertNotIn("--ro-bind /nix/store /nix/store", launcher_text)


if __name__ == "__main__":
    unittest.main()
