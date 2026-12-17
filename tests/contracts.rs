use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use sb::config::Config;
use sb::config::yaml::load_value;
use sb::delegate::{
    AgentKind, DelegateMode, TaskStatus, normalize_repo, validate_git_ref_name, validate_task_id,
};
use sb::error::Result as SbResult;
use sb::policy;
use sb::policy::approval::{self, ApprovalState};
use sb::runtime::snapshot;
use sb::util::{find_in_path, parse_iso_timestamp, random_hex, real_path};

const GUEST_PLAN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/guest/plan.sh");
const SB_BIN: &str = env!("CARGO_BIN_EXE_sb");
const GUEST_DUMP: &str = r#"set -euo pipefail
source "$1"
parse_plan "$2"
printf 'ROOT=%s\n' "$PLAN_PROJECT_ROOT"
printf 'GCD=%s\n' "$PLAN_GIT_COMMON_DIR"
for x in "${PLAN_DEFAULT_ALLOW[@]}"; do printf 'ALLOW=%s\n' "$x"; done
for x in "${PLAN_NETWORK[@]}"; do printf 'NET=%s\n' "$x"; done
for x in "${PLAN_IMPORT_STAGES[@]}"; do printf 'IMP=%s\n' "$x"; done
for x in "${PLAN_PATHS[@]}"; do printf 'PATH=%s\n' "$x"; done
"#;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "sb-contracts-{tag}-{}-{}",
            std::process::id(),
            random_hex(4)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, text).unwrap();
}

fn base_env(home: &Path, xdg: &Path) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("HOME".to_string(), home.to_string_lossy().into_owned()),
        (
            "XDG_CONFIG_HOME".to_string(),
            xdg.to_string_lossy().into_owned(),
        ),
    ])
}

fn write_config(xdg: &Path, yaml: &str) -> PathBuf {
    let path = xdg.join("sb/config.yaml");
    write(&path, yaml);
    path
}

fn git(cwd: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn init_repo(path: &Path) {
    fs::create_dir_all(path).unwrap();
    git(path, &["init", "-q"]);
}

fn err_text<T>(result: SbResult<T>) -> String {
    result.err().expect("expected error").to_string()
}

fn bash4() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = find_in_path("bash").into_iter().collect();
    candidates
        .extend(["/opt/homebrew/bin/bash", "/run/current-system/sw/bin/bash"].map(PathBuf::from));
    candidates.into_iter().find(|candidate| {
        let out = Command::new(candidate)
            .args(["-c", "printf %s \"${BASH_VERSINFO[0]:-0}\""])
            .output()
            .ok();
        let version = out
            .filter(|out| out.status.success())
            .and_then(|out| String::from_utf8(out.stdout).ok());
        version
            .and_then(|v| v.parse::<u32>().ok())
            .is_some_and(|major| major >= 4)
    })
}

#[test]
fn yaml_1_2_strictness_and_trust_hash_normalization() {
    let tmp = TempDir::new("yaml");
    let yaml = tmp.path().join("doc.yaml");
    write(
        &yaml,
        "a: yes\nb: no\nc: on\nd: off\ne: true\nf: 12\ng: text\n",
    );
    let value = load_value(&yaml).unwrap();
    assert_eq!(
        ["a", "b", "c", "d"].map(|k| value[k].clone()),
        ["yes", "no", "on", "off"]
    );
    assert_eq!(
        (value["e"].clone(), value["f"].clone()),
        (json!(true), json!(12))
    );
    assert_eq!(value["g"], "text");
    for text in ["a: 1\na: 2\n", "a: 1\n---\nb: 2\n"] {
        write(&yaml, text);
        assert!(load_value(&yaml).is_err(), "must reject: {text}");
    }

    let home = tmp.path().join("home");
    let xdg = tmp.path().join("xdg");
    write_config(&xdg, "mount_roots:\n  - ~/workspace\n");
    let cfg = Config::load_from_env(&base_env(&home, &xdg)).unwrap();
    let project = home.join("workspace/proj");
    let root = project.to_str().unwrap();
    let sandbox = project.join(".sandbox.yaml");
    write(
        &sandbox,
        "# comment\npaths:\n  - data\nnetwork:\n  - 10.0.0.1\n",
    );
    let first = approval::approve(&cfg, root).unwrap();
    assert_eq!(
        approval::state(&cfg, root).unwrap(),
        ApprovalState::Approved
    );
    write(
        &sandbox,
        "\n\nnetwork:\n\n  - 10.0.0.1   # trailing\n\npaths:\n-   data\n",
    );
    assert_eq!(approval::content_hash(&sandbox).unwrap(), first);
    assert_eq!(
        approval::state(&cfg, root).unwrap(),
        ApprovalState::Approved
    );
    write(&sandbox, "paths:\n  - data\nnetwork:\n  - 10.0.0.2\n");
    assert_eq!(
        approval::state(&cfg, root).unwrap(),
        ApprovalState::Unapproved
    );
}

#[test]
fn config_precedence_and_ceiling_validation() {
    let tmp = TempDir::new("config");
    let home = tmp.path().join("home");
    let xdg = tmp.path().join("xdg");
    fs::create_dir_all(&home).unwrap();

    let empty_env = BTreeMap::from([
        ("HOME".into(), String::new()),
        ("XDG_CONFIG_HOME".into(), String::new()),
    ]);
    let zero = Config::load_from_env(&empty_env).unwrap();
    assert_eq!((zero.ceiling.cpus, zero.ceiling.memory.as_str()), (4, "8G"));
    assert!(!zero.external_publish);
    assert_eq!(zero.publish_dir, "/Data/sandboxes/config");

    let mut empty = base_env(&home, &xdg);
    empty.insert("SB_CONFIG".into(), String::new());
    assert!(Config::load_from_env(&empty).is_err());

    let xdg_path = write_config(&xdg, "cpus: 2\n");
    let explicit = tmp.path().join("explicit.yaml");
    write(&explicit, "cpus: 5\n");
    let mut chosen = base_env(&home, &xdg);
    chosen.insert("SB_CONFIG".into(), explicit.to_string_lossy().into_owned());
    let cfg = Config::load_from_env(&chosen).unwrap();
    assert_eq!(cfg.ceiling.cpus, 5);
    assert_eq!(cfg.config_source, explicit.to_string_lossy());
    assert_ne!(cfg.config_source, xdg_path.to_string_lossy());

    write_config(
        &xdg,
        "msb_home: /file-msb\nmsb_config: /file-config\npublish_dir: \"\"\n",
    );
    let mut overridden = base_env(&home, &xdg);
    overridden.insert("MSB_HOME".into(), "/env-msb".into());
    overridden.insert("MSB_CONFIG_PATH".into(), "/env-config".into());
    let cfg = Config::load_from_env(&overridden).unwrap();
    assert_eq!(
        (cfg.msb_home.as_str(), cfg.msb_config.as_str()),
        ("/env-msb", "/env-config")
    );
    assert_eq!(cfg.runtime_dir, "/env-msb/runtime");
    assert!(!cfg.external_publish);
    assert_eq!(
        cfg.publish_dir,
        format!("{}/Data/sandboxes/config", home.display())
    );

    for (yaml, expected) in [
        ("cpus: lots\n", "expected i64"),
        (
            "network:\n  default_grant:\n    - 1.2.3.4\n",
            "default_grant 只接受 IP:端口",
        ),
        (
            "secrets:\n  token:\n    value: x\n",
            "至少要有一个 allow 目标",
        ),
    ] {
        write_config(&xdg, yaml);
        let err = err_text(Config::load_from_env(&base_env(&home, &xdg)));
        assert!(err.contains(expected), "{yaml} -> {err}");
    }
}

#[test]
fn plan_contract_with_real_guest_plan_sh_and_isolation_boundaries() {
    let tmp = TempDir::new("plan");
    let home = tmp.path().join("home");
    let xdg = tmp.path().join("xdg");
    write_config(
        &xdg,
        "mount_roots:\n  - ~/workspace\nnetwork:\n  policy: public\n  allow:\n    - public\n    - dns\n    - host:tcp:8317\n  default_grant:\n    - 10.0.0.5:443\n",
    );
    let cfg = Config::load_from_env(&base_env(&home, &xdg)).unwrap();
    let project = home.join("workspace/proj");
    init_repo(&project);
    write(&project.join("a.txt"), "a");
    write(&project.join("b.txt"), "b");
    for dir in ["data", "rw"] {
        fs::create_dir_all(project.join(dir)).unwrap();
    }
    write(
        &project.join(".sandbox.yaml"),
        "imports:\n  - src: a.txt\n    target: ~/.config/app/conf\n  - src: b.txt\n    target: ~/.zeta/x\n  - src: a.txt\n    target: ~/.alpha/y\nnetwork:\n  - 192.168.1.5:8080\n  - 10.0.0.9\npaths:\n  - data:ro\n  - rw\n",
    );
    let root = real_path(&project);
    let resolve = |cwd: &Path| {
        policy::resolve_plan(
            cwd.to_str().unwrap(),
            &cfg.ceiling,
            &cfg.home,
            &cfg.config_source,
        )
    };
    let plan = resolve(&project).unwrap();
    assert_eq!(plan.project_root, root);
    assert_eq!(plan.git_common_dir, real_path(&project.join(".git")));
    let imports: Vec<(&str, &str, usize)> = plan
        .imports
        .iter()
        .map(|i| (i.dir.as_str(), i.target.as_str(), i.stage))
        .collect();
    assert_eq!(
        imports,
        vec![
            ("~/.config/app", "~/.config/app/conf", 1),
            ("~/.zeta", "~/.zeta/x", 2),
            ("~/.alpha", "~/.alpha/y", 0),
        ]
    );
    assert_eq!(plan.imports[0].src, real_path(&project.join("a.txt")));
    let data = real_path(&project.join("data"));
    let rw = real_path(&project.join("rw"));
    let paths: Vec<(&str, bool)> = plan
        .paths
        .iter()
        .map(|g| (g.path.as_str(), g.readonly))
        .collect();
    assert_eq!(paths, vec![(data.as_str(), true), (rw.as_str(), false)]);
    assert_eq!(
        plan.network,
        vec!["10.0.0.5:443", "10.0.0.9", "192.168.1.5:8080"]
    );
    assert_eq!(plan.default_allow, vec!["host:tcp:8317"]);

    if let (Some(bash), Some(_jq)) = (bash4(), find_in_path("jq")) {
        let json = serde_json::to_string(&plan).unwrap();
        let out = Command::new(bash)
            .args(["-c", GUEST_DUMP, "x", GUEST_PLAN, &json])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "guest plan: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let expected = format!(
            "ROOT={root}\nGCD={}\nALLOW=host:tcp:8317\nNET=10.0.0.5:443\nNET=10.0.0.9\nNET=192.168.1.5:8080\nIMP=0\t~/.alpha\nIMP=1\t~/.config/app\nIMP=2\t~/.zeta\nPATH={data}\ttrue\nPATH={rw}\tfalse\n",
            plan.git_common_dir
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), expected);
    }

    let outside = tmp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    assert!(err_text(resolve(&outside)).contains("超出沙箱能力上限"));
    write(
        &project.join(".sandbox.yaml"),
        "paths:\n  - ../../../outside\n",
    );
    assert!(err_text(resolve(&project)).contains("超出能力上限"));
    write(&project.join(".sandbox.yaml"), "network:\n  - host:80\n");
    assert!(err_text(resolve(&project)).contains("只接受 IP 或 IP:端口"));
    write(
        &project.join(".sandbox.yaml"),
        "imports:\n  - src: a.txt\n    target: ~/a/../b/c\n",
    );
    assert!(err_text(resolve(&project)).contains("不含 .."));
}

#[test]
fn snapshot_publish_permissions_whitelist_cleanup_and_embedded_runtime() {
    let tmp = TempDir::new("snapshot");
    let home = tmp.path().join("home");
    let xdg = tmp.path().join("xdg");
    let publish = tmp.path().join("publish");
    let msb_home = tmp.path().join("msb");
    write_config(
        &xdg,
        &format!(
            "publish_dir: \"{}\"\nmsb_home: \"{}\"\nmount_roots:\n  - ~/workspace\n",
            publish.display(),
            msb_home.display()
        ),
    );
    let cfg = Config::load_from_env(&base_env(&home, &xdg)).unwrap();
    assert!(!cfg.external_publish);

    let agent = home.join(".pi/agent");
    write(&agent.join("settings.json"), "{}");
    write(&agent.join("auth.json"), "secret");
    write(&agent.join(".env"), "TOKEN=x");
    write(&agent.join(".env.local"), "TOKEN=y");
    write(&agent.join("skills/ok.md"), "ok");
    write(&agent.join("themes/t.json"), "{}");
    std::os::unix::fs::symlink("/nonexistent/target", agent.join("skills/broken")).unwrap();

    let old = publish.join("v-0000000000000000");
    fs::create_dir_all(&old).unwrap();
    let stale = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as libc::time_t
        - 8 * 24 * 3600;
    let c_path = CString::new(old.as_os_str().as_bytes()).unwrap();
    let tv = libc::timeval {
        tv_sec: stale,
        tv_usec: 0,
    };
    assert_eq!(
        unsafe { libc::utimes(c_path.as_ptr(), [tv, tv].as_ptr()) },
        0
    );

    assert_eq!(
        snapshot::ensure_published(&cfg).unwrap(),
        publish.to_string_lossy()
    );
    let current = publish.join("current");
    let target = fs::read_link(&current).unwrap();
    let version = target.to_string_lossy().into_owned();
    assert!(
        version.starts_with("v-") && version.len() == 18,
        "{version}"
    );
    let version_dir = publish.join(&version);
    assert!(
        version_dir.is_dir() && !old.exists(),
        "expired version must be cleaned up"
    );
    let mode = fs::metadata(version_dir.join("post-install.sh"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o755);
    for kept in [
        ".pi/agent/settings.json",
        ".pi/agent/themes/t.json",
        ".pi/agent/skills/ok.md",
    ] {
        assert!(version_dir.join(kept).is_file(), "{kept}");
    }
    for excluded in [
        ".pi/agent/auth.json",
        ".pi/agent/.env",
        ".pi/agent/.env.local",
        ".pi/agent/skills/broken",
    ] {
        assert!(!version_dir.join(excluded).exists(), "{excluded}");
    }
    assert!(
        fs::read_to_string(version_dir.join("declared-paths"))
            .unwrap()
            .contains("settings.json")
    );
    assert_eq!(
        fs::read_to_string(version_dir.join("writable-roots")).unwrap(),
        ".pi\n"
    );
    assert_eq!(
        snapshot::ensure_published(&cfg).unwrap(),
        publish.to_string_lossy()
    );
    assert_eq!(fs::read_link(&current).unwrap(), target);
    assert!(version_dir.is_dir());

    let runtime = snapshot::ensure_runtime(&cfg).unwrap();
    assert_eq!(runtime, cfg.runtime_dir);
    let runtime_current = Path::new(&runtime).join("current");
    assert!(
        fs::read_link(&runtime_current)
            .unwrap()
            .to_string_lossy()
            .starts_with("v-")
    );
    let mut scripts: Vec<String> = fs::read_dir(&runtime_current)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    scripts.sort();
    assert_eq!(
        scripts,
        [
            "guest-status.sh",
            "launcher.sh",
            "layout.sh",
            "netns.sh",
            "plan.sh",
            "registry.sh",
            "sync-guest.sh"
        ]
    );
    for name in &scripts {
        let mode = fs::metadata(runtime_current.join(name))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111, "{name} must be executable");
    }
    assert!(
        fs::read_to_string(runtime_current.join("plan.sh"))
            .unwrap()
            .contains("parse_plan")
    );
}

#[test]
fn desired_fingerprint_ignores_host_dirs_but_tracks_ceiling_fields() {
    let tmp = TempDir::new("desired");
    let home = tmp.path().join("home");
    let xdg = tmp.path().join("xdg");
    fs::create_dir_all(&home).unwrap();

    let base_yaml = "mount_roots:\n  - ~/workspace\n";
    let load_desired = |yaml: &str| {
        write_config(&xdg, yaml);
        let cfg = Config::load_from_env(&base_env(&home, &xdg)).unwrap();
        sb::runtime::desired(&cfg).unwrap()
    };

    let baseline_desired = load_desired(base_yaml);
    let baseline = baseline_desired.fingerprint();
    let moved = load_desired(
        "mount_roots:\n  - ~/workspace\nmise:\n  host_dir: /other/mise\nmsb_home: /other/msb\n",
    );
    assert_eq!(moved.fingerprint(), baseline);

    for yaml in [
        "cpus: 8\nmount_roots:\n  - ~/workspace\n",
        "memory: 16G\nmount_roots:\n  - ~/workspace\n",
        "mount_roots:\n  - ~/other\n",
        "mount_roots:\n  - ~/workspace\nnetwork:\n  policy: public\n  allow:\n    - public\n",
    ] {
        assert_ne!(load_desired(yaml).fingerprint(), baseline, "{yaml}");
    }

    let cfg = Config::load_from_env(&base_env(&home, &xdg)).unwrap();
    let desired = sb::runtime::desired(&cfg).unwrap();
    let conf = desired.msb_conf();
    let mounts: Vec<&str> = conf["mounts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let expected_mise = format!(
        "{}:{}:rw",
        real_path(Path::new(&cfg.mise_host_dir)),
        sb::config::MISE_GUEST_MOUNT
    );
    let expected_runtime = format!(
        "{}:{}:ro,stat-virt=relaxed",
        real_path(Path::new(&cfg.runtime_dir)),
        sb::config::RUNTIME_MOUNT
    );
    assert!(mounts.contains(&expected_mise.as_str()));
    assert!(mounts.contains(&expected_runtime.as_str()));
    assert!(mounts.iter().all(|mount| !mount.contains("__SB_")));
}

#[test]
fn utility_parsers_delegate_validation_and_binary_cli_contract() {
    assert_eq!(parse_iso_timestamp("1970-01-01T00:00:00Z"), Some(0.0));
    let z = parse_iso_timestamp("2026-01-02T03:04:05Z").unwrap();
    assert_eq!(parse_iso_timestamp("2026-01-02T03:04:05"), Some(z));
    assert_eq!(parse_iso_timestamp("2026-01-02T11:04:05+08:00"), Some(z));
    assert_eq!(
        parse_iso_timestamp("2026-01-02T03:04:05.500Z"),
        Some(z + 0.5)
    );
    assert_eq!(parse_iso_timestamp("2026-02-30T00:00:00Z"), None);
    assert_eq!(parse_iso_timestamp("not-a-date"), None);

    let tmp = TempDir::new("util");
    let real = tmp.path().join("real");
    fs::create_dir_all(&real).unwrap();
    let link = tmp.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert_eq!(
        real_path(&link.join("sub/new")),
        format!("{}/sub/new", real_path(&real))
    );

    assert!(validate_task_id("20260101-123456-abcd").is_ok());
    for bad in ["short", "20260101-123456-ABCD", "20260101_123456_abcd"] {
        assert!(validate_task_id(bad).is_err(), "{bad}");
    }
    assert!(validate_git_ref_name("feat/foo-1", "branch").is_ok());
    for bad in [
        "", "-x", "/x", ".x", "x/", "x.lock", "a..b", "a b", "@{", "@",
    ] {
        assert!(validate_git_ref_name(bad, "branch").is_err(), "{bad}");
    }
    for url in [
        "git@github.com:Owner/Repo.git",
        "https://github.com/Owner/Repo",
        "https://github.com/Owner/Repo/",
        "ssh://git@github.com/Owner/Repo.git",
    ] {
        let want = (
            "https://github.com/Owner/Repo.git".to_string(),
            Some("Owner/Repo".to_string()),
        );
        assert_eq!(
            normalize_repo(url, DelegateMode::Pr).unwrap(),
            want,
            "{url}"
        );
    }
    let gitlab = "https://gitlab.com/a/b.git";
    assert!(normalize_repo(gitlab, DelegateMode::Pr).is_err());
    assert_eq!(
        normalize_repo(gitlab, DelegateMode::Report).unwrap(),
        (gitlab.into(), None)
    );
    assert_eq!(json!([AgentKind::Pi, AgentKind::Omp]), json!(["pi", "omp"]));
    assert_eq!(
        json!([DelegateMode::Pr, DelegateMode::Report]),
        json!(["pr", "report"])
    );
    assert_eq!(
        json!([
            TaskStatus::Queued,
            TaskStatus::Running,
            TaskStatus::PrOpened,
            TaskStatus::Completed,
            TaskStatus::Failed
        ]),
        json!(["queued", "running", "pr_opened", "completed", "failed"])
    );

    let help = Command::new(SB_BIN).arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).lines().count() <= 50);

    let home = tmp.path().join("home");
    let xdg = tmp.path().join("xdg");
    let project = tmp.path().join("workspace/proj");
    init_repo(&project);
    let workspace = tmp.path().join("workspace");
    write_config(
        &xdg,
        &format!("mount_roots:\n  - \"{}\"\n", workspace.display()),
    );
    let out = Command::new(SB_BIN)
        .args(["--debug", "plan", "--json"])
        .current_dir(&project)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &xdg)
        .env_remove("SB_CONFIG")
        .env_remove("SB_DEBUG")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value: Value = serde_json::from_slice(&out.stdout).expect("clean JSON stdout");
    assert_eq!(value["project_root"], real_path(&project));
    assert!(String::from_utf8_lossy(&out.stderr).contains("[sb:debug]"));
}
