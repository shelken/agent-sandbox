use std::collections::BTreeMap;
use std::ffi::{CString, OsStr};
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use sb::config::Config;
use sb::config::yaml::load_value;
use sb::delegate::nodes::{NodeState, NodeStatus, gc_local};
use sb::delegate::{
    AgentKind, DelegateMode, TaskStatus, normalize_repo, parse_positive_f64, validate_git_ref_name,
    validate_task_id,
};
use sb::error::Result as SbResult;
use sb::policy;
use sb::policy::approval::{self, ApprovalState};
use sb::runtime::snapshot;
use sb::util::{
    PrivateTempFile, find_in_path, parse_iso_timestamp, random_hex, real_path, sha256_hex,
};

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
    let paths: Vec<(&str, bool)> = plan
        .paths
        .iter()
        .map(|g| (g.path.as_str(), g.readonly))
        .collect();
    assert_eq!(paths, vec![(root.as_str(), false), (data.as_str(), true)]);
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
            "ROOT={root}\nGCD={}\nALLOW=host:tcp:8317\nNET=10.0.0.5:443\nNET=10.0.0.9\nNET=192.168.1.5:8080\nIMP=0\t~/.alpha\nIMP=1\t~/.config/app\nIMP=2\t~/.zeta\nPATH={root}\tfalse\nPATH={data}\ttrue\n",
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
fn shared_paths_apply_without_trust_and_merge_by_real_path() {
    let tmp = TempDir::new("shared");
    let home = tmp.path();
    let xdg = home.join("xdg");
    let project = home.join("workspace/project");
    let data = home.join("workspace/data");
    let docs = home.join("workspace/docs");
    for path in [&project, &data, &docs] {
        fs::create_dir_all(path).unwrap();
    }
    std::os::unix::fs::symlink(&data, project.join("alias")).unwrap();
    write_config(
        &xdg,
        "shared_paths:\n  - ~/workspace/data\n  - ${HOME}/workspace/docs:ro\n  - { path: ~/workspace/project, readonly: false }\nworktree_root: ~/workspace/trees\n",
    );
    let cfg = Config::load_from_env(&base_env(home, &xdg)).unwrap();
    let resolve = || {
        policy::resolve_plan(
            project.to_str().unwrap(),
            &cfg.ceiling,
            &cfg.home,
            &cfg.config_source,
        )
        .unwrap()
    };
    let plan = resolve();
    assert!(!home.join("workspace/trees").exists());
    let data = real_path(&data);
    let docs = real_path(&docs);
    assert_eq!(
        json!(plan.paths),
        json!([
            {"path":data,"readonly":false},
            {"path":docs,"readonly":true},
            {"path":real_path(&project),"readonly":false}
        ])
    );
    let text = approval::render(&cfg, &plan).unwrap();
    assert!(text.contains(&format!("{docs}（只读）")));
    if let (Some(bash), Some(_)) = (bash4(), find_in_path("jq")) {
        let out = Command::new(bash)
            .args(["-c", GUEST_DUMP, "x", GUEST_PLAN, &json!(plan).to_string()])
            .output()
            .unwrap();
        assert!(out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stdout)
                .contains(&format!("PATH={data}\tfalse\nPATH={docs}\ttrue\n"))
        );
    }
    write(
        &project.join(".sandbox.yaml"),
        "paths: [alias:ro, ../docs]\n",
    );
    let merged = resolve();
    assert_eq!(merged.paths.len(), 3);
    assert!(merged.paths[..2].iter().all(|p| p.readonly));
    assert!(!merged.paths[2].readonly);
}

#[test]
fn readonly_grants_must_keep_the_project_writable() {
    let tmp = TempDir::new("readonly");
    let home = tmp.path();
    let xdg = home.join("xdg");
    let workspace = home.join("workspace");
    let project = workspace.join("project");
    let docs = project.join("docs");
    fs::create_dir_all(&docs).unwrap();
    let resolve = |yaml: &str| {
        write_config(&xdg, yaml);
        let cfg = Config::load_from_env(&base_env(home, &xdg)).unwrap();
        policy::resolve_plan(
            project.to_str().unwrap(),
            &cfg.ceiling,
            &cfg.home,
            &cfg.config_source,
        )
    };
    assert_eq!(
        json!(resolve("{}").unwrap().paths),
        json!([{"path":real_path(&project),"readonly":false}])
    );
    assert_eq!(
        json!(resolve("shared_paths: [~/workspace]\n").unwrap().paths),
        json!([{"path":real_path(&workspace),"readonly":false}])
    );
    let err = err_text(resolve("shared_paths: [~/workspace:ro]\n"));
    assert!(
        err.contains("只读")
            && err.contains("project_root")
            && err.contains(&real_path(&workspace))
            && err.contains(&real_path(&project)),
        "{err}"
    );
    let yaml = "shared_paths: [~/workspace, { path: ~/workspace/project/docs, readonly: true }]\n";
    assert_eq!(
        json!(resolve(yaml).unwrap().paths),
        json!([
            {"path":real_path(&workspace),"readonly":false},
            {"path":real_path(&docs),"readonly":true}
        ])
    );
    write(&project.join(".sandbox.yaml"), "paths: ['.:ro']\n");
    let err = err_text(resolve(yaml));
    assert!(
        err.contains("只读") && err.contains("project_root"),
        "{err}"
    );
}

#[test]
fn nested_mounts_inherit_the_nearest_retained_ancestor_mode() {
    let tmp = TempDir::new("nested-mounts");
    let home = tmp.path();
    let xdg = home.join("xdg");
    let project = home.join("workspace/project");
    let docs = project.join("docs");
    let cache = docs.join("sub/cache");
    let sibling = project.join("docs-other");
    fs::create_dir_all(cache.join("rw")).unwrap();
    fs::create_dir_all(&sibling).unwrap();
    write(
        &project.join(".sandbox.yaml"),
        "paths: [docs:ro, docs-other:ro, docs/sub:ro, docs/sub/cache, docs/sub/cache/rw]\n",
    );
    let cfg = Config::load_from_env(&base_env(home, &xdg)).unwrap();
    let plan = policy::resolve_plan(
        project.to_str().unwrap(),
        &cfg.ceiling,
        &cfg.home,
        &cfg.config_source,
    )
    .unwrap();
    assert_eq!(
        json!(plan.paths),
        json!([
            {"path":real_path(&project),"readonly":false},
            {"path":real_path(&docs),"readonly":true},
            {"path":real_path(&sibling),"readonly":true},
            {"path":real_path(&cache),"readonly":false}
        ])
    );
}

#[test]
fn shared_paths_require_existing_absolute_paths_inside_mount_roots() {
    let tmp = TempDir::new("shared-invalid");
    let home = tmp.path();
    let xdg = home.join("xdg");
    let project = home.join("workspace");
    fs::create_dir_all(&project).unwrap();
    std::os::unix::fs::symlink(home, project.join("escape")).unwrap();
    for (path, reason) in [
        ("workspace", "绝对路径"),
        ("~/workspace/missing", "不存在"),
        ("~", "mount_roots"),
        ("~/workspace/escape", "mount_roots"),
    ] {
        write_config(&xdg, &format!("shared_paths: ['{path}']\n"));
        let cfg = Config::load_from_env(&base_env(home, &xdg)).unwrap();
        let err = err_text(policy::resolve_plan(
            project.to_str().unwrap(),
            &cfg.ceiling,
            &cfg.home,
            &cfg.config_source,
        ));
        assert!(
            err.contains("shared_paths") && err.contains(reason),
            "{err}"
        );
    }
}

#[test]
fn git_worktrees_share_the_main_repo_parent_and_respect_mount_roots() {
    let tmp = TempDir::new("worktrees");
    let home = tmp.path();
    let xdg = home.join("xdg");
    let workspace = home.join("workspace");
    let repo = workspace.join("example");
    let linked = workspace.join("linked tree");
    let parent = workspace.join("trees/example");
    init_repo(&repo);
    git(
        &repo,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "commit",
            "--allow-empty",
            "--no-gpg-sign",
            "-qm",
            "init",
        ],
    );
    let add = |path: &Path| {
        git(
            &repo,
            &["worktree", "add", "--detach", path.to_str().unwrap()],
        )
    };
    add(&linked);
    let resolve = |cwd: &Path, yaml: &str| {
        write_config(&xdg, yaml);
        let cfg = Config::load_from_env(&base_env(home, &xdg)).unwrap();
        policy::resolve_plan(
            cwd.to_str().unwrap(),
            &cfg.ceiling,
            &cfg.home,
            &cfg.config_source,
        )
    };
    let yaml = "worktree_root: ${HOME}/workspace/trees\n";
    for cwd in [&linked, &repo] {
        let plan = resolve(cwd, yaml).unwrap();
        assert!(parent.is_dir());
        assert_eq!(plan.git_common_dir, real_path(&repo.join(".git")));
        assert_eq!(
            json!(plan.paths),
            json!([
                {"path":real_path(&repo),"readonly":false},
                {"path":real_path(&linked),"readonly":false},
                {"path":real_path(&parent),"readonly":false}
            ])
        );
    }
    let err = err_text(resolve(&linked, "shared_paths: [~/workspace/example:ro]\n"));
    assert!(
        err.contains("只读")
            && err.contains("git_common_dir")
            && err.contains(&real_path(&repo.join(".git"))),
        "{err}"
    );
    let bare = workspace.join("bare.git");
    let checkout = workspace.join("checkout");
    git(&repo, &["clone", "--bare", ".", bare.to_str().unwrap()]);
    git(
        &bare,
        &["worktree", "add", "--detach", checkout.to_str().unwrap()],
    );
    let plan = resolve(&checkout, "{}").unwrap();
    assert_eq!(plan.git_common_dir, real_path(&bare));
    assert_eq!(
        json!(plan.paths),
        json!([
            {"path":real_path(&bare),"readonly":false},
            {"path":real_path(&checkout),"readonly":false}
        ])
    );
    let next = parent.join("next");
    add(&next);
    let plan = resolve(&next, yaml).unwrap();
    assert_eq!(
        json!(plan.paths),
        json!([
            {"path":real_path(&repo),"readonly":false},
            {"path":real_path(&linked),"readonly":false},
            {"path":real_path(&parent),"readonly":false}
        ])
    );
    fs::remove_dir_all(&linked).unwrap();
    let plan = resolve(&repo, "shared_paths: [~/workspace/trees/example/next:ro]\n").unwrap();
    assert_eq!(
        json!(plan.paths),
        json!([
            {"path":real_path(&repo),"readonly":false},
            {"path":real_path(&next),"readonly":true}
        ])
    );
    std::os::unix::fs::symlink(home, workspace.join("escape")).unwrap();
    let err = err_text(resolve(
        &repo,
        "worktree_root: ~/workspace/escape/outside\n",
    ));
    assert!(
        err.contains("worktree_root") && err.contains("mount_roots"),
        "{err}"
    );
    assert!(!home.join("outside").exists());
    add(&home.join("outside"));
    let err = err_text(resolve(&repo, yaml));
    assert!(
        err.contains("git worktree") && err.contains("mount_roots"),
        "{err}"
    );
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
    let shared = load_desired(
        "mount_roots: [~/workspace]\nshared_paths: [~/workspace]\nworktree_root: ~/workspace/trees\n",
    );
    assert_eq!(
        shared.msb_conf()["mounts"],
        baseline_desired.msb_conf()["mounts"]
    );
    assert_eq!(shared.fingerprint(), baseline);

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
fn node_probe_separates_host_errors_from_transport_and_leaves_home_untouched() {
    let tmp = TempDir::new("node-probe");
    let home = tmp.path().join("home");
    let bin = tmp.path().join("bin");
    fs::create_dir(&bin).unwrap();
    std::os::unix::fs::symlink(find_in_path("uname").unwrap(), bin.join("uname")).unwrap();

    let run = |args: &[&str]| {
        Command::new(SB_BIN)
            .env_clear()
            .env("HOME", &home)
            .env("PATH", &bin)
            .args(args)
            .output()
            .unwrap()
    };
    let output = run(&["nodes", "--node", "local", "--debug", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let nodes: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(nodes[0]["state"], "unhealthy");
    assert_eq!(nodes[0]["reachable"], true);
    assert_eq!(nodes[0]["missing_tools"], json!(["git", "msb", "gh"]));
    assert!(String::from_utf8_lossy(&output.stderr).contains("node.probe"));

    let output = run(&["_node", "probe", "--brief"]);
    assert!(output.status.success(), "{output:?}");
    let brief: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(brief["protocol"], 1);
    assert!(brief.get("disk").is_none());
    assert!(brief.get("delegate").is_none());

    let output = run(&["nodes", "--node", "example.invalid", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let nodes: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(nodes[0]["state"], "unreachable");
    assert_eq!(nodes[0]["reachable"], false);
    assert!(!home.exists());

    let shims = home.join(".local/share/mise/shims");
    fs::create_dir_all(&shims).unwrap();
    std::os::unix::fs::symlink("/usr/bin/false", shims.join("msb")).unwrap();
    let output = run(&["_node", "probe", "--brief"]);
    let brief: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(brief["missing_tools"], json!(["git", "msb", "gh"]));
}

#[test]
fn remote_probe_contract_checks_protocol_and_delivery_requirements() {
    let bare = NodeStatus::from_probe("worker", b"sb-host Linux x86_64 ok msb gh\n").unwrap();
    assert_eq!(bare.state, NodeState::NotDeployed);
    assert_eq!(bare.missing_tools, ["sb", "msb", "gh"]);
    assert!(bare.require_mode(DelegateMode::Report).is_err());
    let denied = NodeStatus::from_probe("worker", b"sb-host Linux aarch64 denied\n").unwrap();
    assert_eq!(denied.state, NodeState::Unhealthy);
    assert_eq!(denied.platform.as_deref(), Some("linux/arm64"));

    let mut reply = json!({
        "node": "remote", "reachable": true, "platform": "darwin/arm64",
        "protocol": 1, "state": "ready", "missing_tools": ["gh"]
    });
    let parse = |reply: &Value| {
        NodeStatus::from_probe("worker", &serde_json::to_vec(reply).unwrap()).unwrap()
    };
    let ready = parse(&reply);
    assert_eq!(ready.node, "worker");
    ready.require_mode(DelegateMode::Report).unwrap();
    assert!(ready.require_mode(DelegateMode::Pr).is_err());
    let mut installed = reply.clone();
    installed["missing_tools"] = json!([]);
    parse(&installed).require_mode(DelegateMode::Pr).unwrap();
    installed["gh_error"] = json!("gh 不支持 pr create");
    let incompatible_gh = parse(&installed);
    incompatible_gh.require_mode(DelegateMode::Report).unwrap();
    assert!(incompatible_gh.require_mode(DelegateMode::Pr).is_err());
    for state in ["ready", "not_deployed"] {
        reply["state"] = json!(state);
        for version in [Value::Null, json!(0)] {
            reply["protocol"] = version;
            let incompatible = parse(&reply);
            assert_eq!(incompatible.state, NodeState::Unhealthy);
            assert!(incompatible.require_mode(DelegateMode::Report).is_err());
        }
    }
}

#[test]
fn remote_command_skips_stale_mise_shims_in_inherited_path() {
    let tmp = TempDir::new("remote-path");
    let shims = tmp.path().join(".local/share/mise/shims");
    let bin = tmp.path().join(".local/share/sb/bin");
    fs::create_dir_all(&shims).unwrap();
    fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink("/usr/bin/false", shims.join("sb")).unwrap();
    std::os::unix::fs::symlink("/bin/echo", bin.join("sb")).unwrap();
    let output = Command::new("/bin/sh")
        .arg("-c")
        .arg(sb::delegate::remote::remote_sb_command(["selected"]))
        .env_clear()
        .env("HOME", tmp.path())
        .env("USER", "nobody")
        .env("MISE_NO_CONFIG", "1")
        .env("MISE_OFFLINE", "true")
        .env("PATH", format!("{}:/usr/bin:/bin", shims.display()))
        .output()
        .unwrap();
    assert_eq!(output.stdout, b"selected\n");
    assert!(shims.join("sb").is_symlink());
}

#[test]
fn bootstrap_reuses_tools_and_protects_unmanaged_files() {
    let tmp = TempDir::new("bootstrap-link");
    let bin = tmp.path().join(".local/share/sb/bin");
    fs::create_dir_all(&bin).unwrap();
    let sb = bin.join("sb");
    let pins = sha256_hex(include_bytes!("../bootstrap.toml"));
    let install = || {
        Command::new(SB_BIN)
            .args([
                "_node",
                "bootstrap",
                "--pins",
                &pins,
                "--archive",
                "absent.tar.gz",
            ])
            .env_clear()
            .env("HOME", tmp.path())
            .env("PATH", &bin)
            .output()
            .unwrap()
    };
    write(&sb, "keep");
    assert!(String::from_utf8_lossy(&install().stderr).contains("已存在但不可用"));
    assert_eq!(fs::read_to_string(&sb).unwrap(), "keep");
    fs::remove_file(&sb).unwrap();
    std::os::unix::fs::symlink(SB_BIN, &sb).unwrap();
    assert!(install().status.success());
    fs::remove_file(&sb).unwrap();
    let target = tmp.path().join("external/sb");
    std::os::unix::fs::symlink(&target, &sb).unwrap();
    assert!(String::from_utf8_lossy(&install().stderr).contains("保留非托管链接"));
    assert_eq!(fs::read_link(&sb).unwrap(), target);
    assert_eq!(fs::read_dir(bin).unwrap().count(), 1);
}

#[test]
fn bootstrap_rejects_corrupt_archive_before_installing() {
    let tmp = TempDir::new("bootstrap");
    let archive = tmp.path().join("sb.tar.gz");
    write(&archive, "corrupt");
    let output = Command::new("/bin/sh")
        .arg("-c")
        .arg(sb::delegate::remote::remote_sb_command([
            "seed",
            &sha256_hex(b"original"),
        ]))
        .env_clear()
        .env("HOME", tmp.path())
        .env("PATH", "/usr/bin:/bin")
        .stdin(fs::File::open(&archive).unwrap())
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("SHA-256 校验失败"));
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
}

#[test]
fn node_context_count_does_not_sweep_stale_directories() {
    let tmp = TempDir::new("context-count");
    let contexts = tmp.path().join("contexts");
    let stale = contexts.join("stale");
    fs::create_dir_all(&stale).unwrap();
    let output = Command::new("bash")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/guest/launcher.sh"))
        .arg("--count-live")
        .env("SB_CONTEXTS_DIR", &contexts)
        .env("SB_CONFIG_DIR", tmp.path())
        .env("SB_DATA_DIR", tmp.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"0\n");
    assert!(stale.is_dir());
    assert!(!contexts.join(".slot.lock").exists());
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

    let version = Command::new(SB_BIN).arg("--version").output().unwrap();
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8_lossy(&version.stdout),
        format!("sb {}\n", env!("CARGO_PKG_VERSION"))
    );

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

#[test]
fn batch_regression_delegatedir_env_yaml_merge_and_null_semantics() {
    let tmp = TempDir::new("batch0");
    let home = tmp.path().join("home");
    let xdg = tmp.path().join("xdg");

    // 空 delegate.root_dir 与空 msb_home 回退默认路径
    let workspace = home.join("workspace");
    write_config(
        &xdg,
        &format!(
            "mount_roots:\n  - \"{}\"\nmsb_home: \"\"\ndelegate:\n  root_dir: \"\"\n",
            workspace.display()
        ),
    );
    let cfg = Config::load_from_env(&base_env(&home, &xdg)).unwrap();
    assert!(
        cfg.delegate_root_dir.ends_with("/workspace/.delegate"),
        "{}",
        cfg.delegate_root_dir
    );
    assert_eq!(
        cfg.msb_home,
        format!("{}/Data/sandboxes/msb", home.display())
    );

    // 无关非 UTF-8 环境变量不影响 sb 启动（子进程隔离，不污染当前进程环境）
    let workspace_proj = workspace.join("env-proj");
    init_repo(&workspace_proj);
    let non_utf8_out = Command::new(SB_BIN)
        .args(["plan", "--json"])
        .current_dir(&workspace_proj)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &xdg)
        .env("OTHER_NON_UTF8", OsStr::from_bytes(b"\xff\xfe"))
        .env_remove("SB_CONFIG")
        .output()
        .unwrap();
    assert!(
        non_utf8_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&non_utf8_out.stderr)
    );

    // mount_roots: null 解析为空列表，拒绝一切项目
    write_config(&xdg, "mount_roots: null\n");
    let cfg = Config::load_from_env(&base_env(&home, &xdg)).unwrap();
    assert!(cfg.ceiling.mount_roots.is_empty());
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    assert!(
        err_text(policy::resolve_plan(
            outside.to_str().unwrap(),
            &cfg.ceiling,
            &cfg.home,
            &cfg.config_source
        ))
        .contains("超出沙箱能力上限")
    );

    // network: null / image: null / idle_timeout: null / volume: { name: v } 报错或拒绝
    for (yaml, expected) in [
        (
            "mount_roots:\n  - ~/workspace\nnetwork: null\n",
            "expected struct RawNetwork",
        ),
        (
            "mount_roots:\n  - ~/workspace\nimage: null\n",
            "expected a string",
        ),
        (
            "mount_roots:\n  - ~/workspace\nidle_timeout: null\n",
            "expected a string",
        ),
        (
            "mount_roots:\n  - ~/workspace\nvolume:\n  name: v\n",
            "missing field `size`",
        ),
    ] {
        write_config(&xdg, yaml);
        let err = err_text(Config::load_from_env(&base_env(&home, &xdg)));
        assert!(err.contains(expected), "{yaml} -> {err}");
    }

    // YAML 合并键 <<: *alias 展开（显式键优先、嵌套合并、列表优先级、带 tag 映射）
    let merged_yaml = tmp.path().join("merged.yaml");
    write(
        &merged_yaml,
        "gp: &gp\n  a: 1\n  b: 1\n  c: 1\nbase: &b !custom\n  <<: *gp\n  b: 2\nalt: &alt\n  b: 9\n  c: 3\noverride:\n  a: 10\n  <<: [*b, *alt]\n",
    );
    let value = load_value(&merged_yaml).unwrap();
    assert_eq!(value["override"]["a"], json!(10));
    assert_eq!(value["override"]["b"], json!(2));
    assert_eq!(value["override"]["c"], json!(1));

    // 纯 null / 空注释 .sandbox.yaml 规范化哈希 = sha256("null\n")
    let sandbox = tmp.path().join(".sandbox.yaml");
    write(&sandbox, "null");
    assert_eq!(
        approval::content_hash(&sandbox).unwrap(),
        sha256_hex(b"null\n")
    );
    write(&sandbox, "# only comment\n");
    assert_eq!(
        approval::content_hash(&sandbox).unwrap(),
        sha256_hex(b"null\n")
    );

    // .sandbox.yaml 显式空列表（含 null）通过 resolve_plan 正常解析，且 .git/objects 保留 git_common_dir
    write_config(
        &xdg,
        &format!("mount_roots:\n  - \"{}\"\n", workspace.display()),
    );
    let cfg = Config::load_from_env(&base_env(&home, &xdg)).unwrap();
    let project = workspace.join("proj");
    init_repo(&project);
    write(
        &project.join(".sandbox.yaml"),
        "imports:\npaths:\nnetwork:\n",
    );
    let plan = policy::resolve_plan(
        project.to_str().unwrap(),
        &cfg.ceiling,
        &cfg.home,
        &cfg.config_source,
    )
    .unwrap();
    assert!(plan.imports.is_empty() && plan.network.is_empty());
    assert_eq!(
        json!(plan.paths),
        json!([{"path":real_path(&project),"readonly":false}])
    );

    let objects_dir = project.join(".git/objects");
    let objects_plan = policy::resolve_plan(
        objects_dir.to_str().unwrap(),
        &cfg.ceiling,
        &cfg.home,
        &cfg.config_source,
    )
    .unwrap();
    assert_eq!(
        objects_plan.git_common_dir,
        real_path(&project.join(".git"))
    );

    // 缺 git（子进程空 PATH）时 plan 报错，绝不静默跳过仓库根审批
    let no_git = Command::new(SB_BIN)
        .arg("plan")
        .current_dir(&project)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &xdg)
        .env("PATH", "")
        .env_remove("SB_CONFIG")
        .output()
        .unwrap();
    assert!(!no_git.status.success());
    let no_git_err = String::from_utf8_lossy(&no_git.stderr);
    assert!(no_git_err.contains("找不到 Git"), "{no_git_err}");
}

#[test]
fn batch_regression_gc_permissions_private_tempfile_timeout_and_cli_exit_codes() {
    let tmp = TempDir::new("batch1");
    let home = tmp.path().join("home");
    let xdg = tmp.path().join("xdg");
    let root = tmp.path().join("delegated");
    write_config(
        &xdg,
        &format!(
            "mount_roots:\n  - ~/workspace\ndelegate:\n  root_dir: \"{}\"\n",
            root.display()
        ),
    );
    let cfg = Config::load_from_env(&base_env(&home, &xdg)).unwrap();

    // 非 root 下 tasks/ 或 meta.json 不可读时 gc_local 返回 Err 且绝不误删 repos/
    if unsafe { libc::geteuid() } != 0 {
        let tasks = root.join("tasks");
        let task_id = "20260101-123456-abcd";
        let task_dir = tasks.join(task_id);
        let meta_path = task_dir.join("meta.json");
        let repo_dir = root.join("repos/other/sample.git");
        write(&meta_path, "{}");
        fs::create_dir_all(&repo_dir).unwrap();
        fs::set_permissions(&tasks, fs::Permissions::from_mode(0o000)).unwrap();
        let summary = gc_local(&cfg, 0.0, true, false, "local");
        fs::set_permissions(&tasks, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(summary.is_err(), "tasks 不可读时 gc_local 必须报错");
        assert!(repo_dir.is_dir(), "扫描失败时仓库缓存不能被误删");

        fs::set_permissions(&meta_path, fs::Permissions::from_mode(0o000)).unwrap();
        let meta_err = gc_local(&cfg, 0.0, true, false, "local");
        fs::set_permissions(&meta_path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(meta_err.is_err(), "meta.json 不可读时 gc_local 必须报错");
        assert!(task_dir.is_dir(), "meta.json 不可读时任务目录不能被误删");
        assert!(repo_dir.is_dir(), "meta.json 不可读时仓库缓存不能被误删");
    }

    // sb up 在 msb create 期间收到 SIGINT 后，专属 TMPDIR 下不残留临时 VM 配置 JSON
    let sig_tmp = tmp.path().join("sig-tmp");
    let fake_bin = tmp.path().join("fake-bin");
    let ready = sig_tmp.join("create-started");
    fs::create_dir_all(&sig_tmp).unwrap();
    fs::create_dir_all(&fake_bin).unwrap();
    let fake_msb = fake_bin.join("msb");
    write(
        &fake_msb,
        &format!(
            "#!/bin/sh\ncase \"$1\" in\n  volume) exit 0 ;;\n  inspect) exit 1 ;;\n  create)\n    touch \"{}\"\n    exec sleep 30\n    ;;\nesac\nexit 0\n",
            ready.display()
        ),
    );
    fs::set_permissions(&fake_msb, fs::Permissions::from_mode(0o755)).unwrap();
    let path_env = format!(
        "{}:{}",
        fake_bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut child = Command::new(SB_BIN)
        .arg("up")
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &xdg)
        .env("TMPDIR", &sig_tmp)
        .env("PATH", &path_env)
        .env_remove("SB_CONFIG")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    for _ in 0..100 {
        if ready.is_file() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(ready.is_file(), "fake msb create 必须已启动");
    unsafe {
        // 模拟终端 Ctrl-C：向整个子进程组发送 SIGINT
        libc::kill(-(child.id() as libc::pid_t), libc::SIGINT);
    }
    let status = child.wait().unwrap();
    assert!(!status.success());
    let leaked: Vec<_> = fs::read_dir(&sig_tmp)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("sb-sb-main-") && name.ends_with(".json"))
        .collect();
    assert!(leaked.is_empty(), "SIGINT 后不应残留临时配置: {leaked:?}");

    // 零配置空 HOME 下执行 sb status 不应触发 msb inspect 写入 ~/Data
    let ro_home = tmp.path().join("ro-home");
    let ro_xdg = tmp.path().join("ro-xdg");
    let ro_bin = tmp.path().join("ro-bin");
    fs::create_dir_all(&ro_home).unwrap();
    fs::create_dir_all(&ro_xdg).unwrap();
    fs::create_dir_all(&ro_bin).unwrap();
    let ro_msb = ro_bin.join("msb");
    let ro_called = tmp.path().join("ro-msb-called");
    write(
        &ro_msb,
        &format!("#!/bin/sh\ntouch \"{}\"\nexit 1\n", ro_called.display()),
    );
    fs::set_permissions(&ro_msb, fs::Permissions::from_mode(0o755)).unwrap();
    let ro_status = Command::new(SB_BIN)
        .arg("status")
        .env("HOME", &ro_home)
        .env("XDG_CONFIG_HOME", &ro_xdg)
        .env("PATH", &ro_bin)
        .env_remove("SB_CONFIG")
        .env_remove("MSB_HOME")
        .env_remove("MSB_CONFIG_PATH")
        .output()
        .unwrap();
    assert!(
        ro_status.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&ro_status.stderr)
    );
    assert!(!ro_called.exists(), "MSB_HOME 不存在时不应调用 msb inspect");
    assert!(
        !ro_home.join("Data").exists(),
        "只读 status 不应创建 ~/Data"
    );

    // PrivateTempFile 创建权限 0600 且 Drop 后自动删除
    let temp = PrivateTempFile::create("sb-test-", ".json", b"{}").unwrap();
    let mode = fs::metadata(temp.path()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let path = temp.path().to_path_buf();
    drop(temp);
    assert!(!path.exists(), "Drop 后自动删除");

    // write_atomic_private 落盘权限 0600
    let target = tmp.path().join("private.json");
    sb::util::write_atomic_private(&target, b"{}").unwrap();
    let mode = fs::metadata(&target).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    // 超范围 timeout 被拒绝而不是 panic
    for bad in ["1e30", "1e400"] {
        assert!(parse_positive_f64(bad).is_err(), "{bad}");
    }
    assert!(parse_positive_f64("0.1").is_ok());

    // CLI 退出码契约（兼容旧版 py/sb/cli.py）
    let sb = |args: &[&str]| -> i32 {
        Command::new(SB_BIN)
            .args(args)
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", &xdg)
            .env_remove("SB_CONFIG")
            .output()
            .unwrap()
            .status
            .code()
            .unwrap()
    };
    assert_eq!(sb(&["delegate"]), 0);
    assert_eq!(sb(&["--debug", "delegate"]), 0);
    assert_eq!(sb(&["delegate", "--debug"]), 0);
    assert_eq!(sb(&["delegate", "--"]), 1);
    assert_eq!(sb(&[]), 1);
    assert_eq!(sb(&["sync", "extra"]), 1);
    assert_eq!(
        sb(&[
            "delegate",
            "wait",
            "20260101-000000-abcd",
            "--timeout",
            "1e30"
        ]),
        1
    );
}
