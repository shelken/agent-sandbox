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
        home, tmp = env.home, env.tmp
        workspace = home / "workspace"
        sandboxes = home / "Data" / "sandboxes"

        result = env.sb("status")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(list(workspace.iterdir()), [env.project])
        self.assertFalse(sandboxes.exists())
        self.assertTrue(any(record["MSB_CONFIG_PATH"] is None for record in env.state()["envs"]))

        result = env.sb("up")
        self.assertEqual(result.returncode, 0, result.stderr)

        state = env.state()
        mounts = state["vm"]["conf"]["mounts"]
        cfg = env.cfg()
        mise_dir = Path(cfg.mise_host_dir)
        publish_dir = sandboxes / "config"
        msb_home = sandboxes / "msb"
        runtime_dir = msb_home / "runtime"

        self.assertIn(f"{workspace}:{workspace}", mounts)
        self.assertFalse(any("/nix/store" in str(mount) for mount in mounts))
        self.assertTrue((mise_dir / "data").is_dir())
        self.assertTrue((mise_dir / "cache").is_dir())
        self.assertIn(f"{mise_dir.resolve()}:/opt/sandbox-mise:rw", mounts)
        self.assertIn(f"{publish_dir.resolve()}:/run/sandbox-config:ro,stat-virt=relaxed", mounts)
        self.assertIn(f"{runtime_dir.resolve()}:/opt/sb/runtime:ro,stat-virt=relaxed", mounts)

        current = publish_dir / "current"
        self.assertTrue(current.is_symlink())
        version = os.readlink(current)
        self.assertRegex(version, r"^v-[0-9a-f]{16}$")
        self.assertNotIn("runtime", os.listdir(publish_dir / version))
        self.assertTrue((current / "guest-env.sh").is_file())
        self.assertNotIn("MISE_PREFER_OFFLINE", (current / "guest-env.sh").read_text())

        runtime_current = runtime_dir / "current"
        self.assertTrue(runtime_current.is_symlink())
        self.assertRegex(os.readlink(runtime_current), r"^v-[0-9a-f]{16}$")
        launcher = runtime_current / "launcher.sh"
        self.assertTrue(launcher.is_file())
        self.assertTrue(launcher.stat().st_mode & 0o111)

        msb_config = msb_home / "microsandbox-config.json"
        config_data = json.loads(msb_config.read_text())
        self.assertEqual(config_data["version"], 1)
        self.assertEqual(config_data["home"], str(msb_home))
        self.assertEqual(config_data["paths"]["cache"], str(home / ".cache" / "microsandbox"))
        self.assertTrue(config_data["sandbox_defaults"]["disable_metrics_sample"])

        expected_env = {"MSB_HOME": str(msb_home), "MSB_CONFIG_PATH": str(msb_config)}
        self.assertTrue(state["envs"])
        self.assertEqual(state["envs"][-1], expected_env)

        self.assertEqual(cfg.runtime_dir, str(runtime_dir))
        self.assertEqual(cfg.launcher, "/opt/sb/runtime/current/launcher.sh")
        self.assertEqual(cfg.delegate_root_dir, str(workspace / ".delegate"))

        fingerprint = state["vm"]["labels"]["ceiling_fingerprint"]
        other_msb = tmp / "other-msb"
        result = env.sb("status", MSB_HOME=str(other_msb))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"当前指纹: {fingerprint}", result.stdout)
        self.assertIn("上限一致: consistent", result.stdout)
        self.assertFalse(other_msb.exists())

        bad_config = env.write_config("msb_config: 123\n")
        result = env.sb("status")
        self.assertEqual(result.returncode, 1)
        self.assertIn("msb_config 必须是字符串", result.stderr)
        self.assertIn(str(bad_config), result.stderr)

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

        bad_config = tmp / "bad.yaml"
        bad_config.write_text("host_credentials: 123\n")
        result = env.sb("status", SB_CONFIG=str(bad_config))
        self.assertEqual(result.returncode, 1)
        self.assertIn(str(bad_config), result.stderr)
        self.assertIn("host_credentials 必须是布尔值", result.stderr)

    def test_snapshot_permissions_filtering_idempotency_and_layout(self):
        env = self.test_env
        home, tmp = env.home, env.tmp
        agent_dir = home / ".pi" / "agent"
        (agent_dir / "skills").mkdir(parents=True)
        (agent_dir / "auth.json").write_text("SECRET\n")
        (agent_dir / "skills" / "leak.key").write_text("k\n")

        env.write_config("{}\n")
        cfg = env.cfg()
        publish_dir = home / "Data" / "sandboxes" / "config"

        self.assertEqual(snapshot.ensure_published(cfg), str(publish_dir))
        current = publish_dir / "current"
        excluded_version = os.readlink(current)
        self.assertRegex(excluded_version, r"^v-[0-9a-f]{16}$")
        self.assertEqual((current / "writable-roots").read_text(), "")
        self.assertEqual((current / "declared-paths").read_text(), "")
        self.assertFalse((current / ".pi").exists())

        (agent_dir / "settings.json").write_text('{"a": 1}\n')
        (agent_dir / "sessions").mkdir()
        (agent_dir / "sessions" / "s.json").write_text("x\n")
        run_script = agent_dir / "skills" / "run.sh"
        run_script.write_text("#!/bin/sh\necho hi\n")
        run_script.chmod(0o755)
        external = home / ".agents" / "skills" / "ext"
        external.mkdir(parents=True)
        (external / "SKILL.md").write_text("# ext\n")
        (agent_dir / "skills" / "ext").symlink_to(external)
        (agent_dir / "skills" / "loop").symlink_to(agent_dir / "skills")

        snapshot.ensure_published(cfg)
        version = os.readlink(current)
        self.assertRegex(version, r"^v-[0-9a-f]{16}$")
        self.assertNotEqual(version, excluded_version)
        settings_file = current / ".pi" / "agent" / "settings.json"
        self.assertEqual(settings_file.stat().st_mode & 0o777, 0o644)
        self.assertEqual((current / ".pi" / "agent" / "skills" / "run.sh").stat().st_mode & 0o777, 0o755)
        self.assertEqual((current / ".pi" / "agent" / "skills" / "ext" / "SKILL.md").read_text(), "# ext\n")
        for hidden in ("auth.json", "sessions", "skills/leak.key", "skills/loop"):
            self.assertFalse((current / ".pi" / "agent" / hidden).exists())
        declared = (current / "declared-paths").read_text().splitlines()
        self.assertEqual(declared, [".pi/agent/settings.json", ".pi/agent/skills"])
        self.assertEqual((current / "writable-roots").read_text(), ".pi\n")

        version_dir = publish_dir / version
        before_stat = version_dir.stat()
        before_names = sorted(os.listdir(publish_dir))
        snapshot.ensure_published(cfg)
        after_stat = version_dir.stat()
        self.assertEqual((before_stat.st_ino, before_stat.st_mtime_ns), (after_stat.st_ino, after_stat.st_mtime_ns))
        self.assertEqual(os.readlink(current), version)
        self.assertEqual(sorted(os.listdir(publish_dir)), before_names)

        (agent_dir / "settings.json").write_text('{"a": 2}\n')
        snapshot.ensure_published(cfg)
        second_version = os.readlink(current)
        self.assertNotEqual(second_version, version)
        self.assertTrue(version_dir.is_dir())
        self.assertEqual((publish_dir / second_version / ".pi" / "agent" / "settings.json").read_text(), '{"a": 2}\n')

        guest_env_text = (current / "guest-env.sh").read_text()
        self.assertNotIn("MISE_PREFER_OFFLINE", guest_env_text)

        data_dir = tmp / "data"
        guest_env_copy = tmp / "guest-env-test.sh"
        guest_env_copy.write_text(
            guest_env_text.replace("/run/sandbox-config", str(publish_dir)).replace("/data", str(data_dir))
        )
        layout_script = (
            "set -euo pipefail\n"
            'source "$1"\n'
            'export SB_CONFIG_MOUNT="$2"\n'
            'export SB_CONFIG_DIR="$2/current"\n'
            'export SB_DATA_DIR="$3"\n'
            'source "$4"\n'
            "prepare_declared_layout 0\n"
            'printf "%s\\n" "${LAYOUT_ARGS[@]}"\n'
        )
        layout_run = subprocess.run(
            ["bash", "-c", layout_script, "x", str(guest_env_copy), str(publish_dir), str(data_dir), str(GUEST_DIR / "layout.sh")],
            capture_output=True,
            text=True,
            env={"PATH": os.environ["PATH"]},
        )
        self.assertEqual(layout_run.returncode, 0, layout_run.stderr)
        layout_lines = layout_run.stdout.splitlines()

        def has_triple(first, second, third):
            return any(layout_lines[i : i + 3] == [first, second, third] for i in range(len(layout_lines) - 2))

        settings_backing = f"{(publish_dir / 'current').resolve()}/.pi/agent/settings.json"
        self.assertTrue(has_triple("--ro-bind", settings_backing, "/root/.pi/agent/settings.json"))
        self.assertTrue(has_triple("--bind", f"{data_dir}/home/.pi", "/root/.pi"))

        env.write_config(json.dumps({"tools": {"node": "20"}}))
        sync_result = env.sb("sync")
        self.assertEqual(sync_result.returncode, 0, sync_result.stderr)
        self.assertIn('"node" = "20"', (current / "mise.toml").read_text())
        sync_calls = [
            call
            for call in env.state()["calls"]
            if call[0] == "exec" and any("sync-guest.sh" in str(arg) for arg in call)
        ]
        self.assertTrue(sync_calls)

    def test_doctor_is_read_only_and_reports_missing_msb(self):
        env = self.test_env
        home = env.home
        sandboxes = home / "Data" / "sandboxes"

        result = env.sb("doctor")
        self.assertEqual(result.returncode, 0, result.stderr)
        cfg = env.cfg()
        self.assertIn(f"配置: {cfg.config_source}", result.stdout)
        self.assertIn(f"挂载根: {', '.join(cfg.ceiling.mount_roots)}", result.stdout)
        self.assertFalse(sandboxes.exists())
        self.assertEqual(list((home / "workspace").iterdir()), [env.project])
        state = env.state()
        self.assertEqual(state["calls"][-1], ["doctor"])
        self.assertIsNone(state["envs"][-1]["MSB_CONFIG_PATH"])

        (env.tmp / "bin" / "msb").unlink()
        gitdir = env.tmp / "gitbin"
        gitdir.mkdir()
        (gitdir / "git").symlink_to(shutil.which("git"))
        result = env.sb("doctor", PATH=str(gitdir))
        self.assertEqual(result.returncode, 1)
        self.assertIn("mise use -g microsandbox", result.stderr)

    def test_guest_launcher_standalone_and_optional_nix_store(self):
        for script in sorted(GUEST_DIR.glob("*.sh")):
            result = subprocess.run(["bash", "-n", str(script)], capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)

        env = {key: value for key, value in os.environ.items() if key != "SB_CONFIG_DIR"}
        scratch = Path(tempfile.mkdtemp(prefix="sb-ctx-"))
        self.addCleanup(shutil.rmtree, scratch, ignore_errors=True)
        env.update(SB_CONTEXTS_DIR=str(scratch), SB_DATA_DIR=str(scratch / "data"))
        result = subprocess.run(["bash", "-x", str(GUEST_DIR / "launcher.sh")], capture_output=True, text=True, env=env)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("参数不足", result.stderr)
        self.assertNotIn("unbound variable", result.stderr)
        self.assertIn("MISE_PREFER_OFFLINE=1", result.stderr)

        launcher_text = (GUEST_DIR / "launcher.sh").read_text()
        self.assertIn("--ro-bind-try /nix/store /nix/store", launcher_text)
        self.assertNotIn("--ro-bind /nix/store /nix/store", launcher_text)


if __name__ == "__main__":
    unittest.main()
