use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use crate::bail;
use crate::config::Config;
use crate::error::{Result, SbError};
use crate::runtime::locks::{FileLock, LockError};
use crate::runtime::msb::Msb;
use crate::runtime::tools;
use crate::util::{exit_code, find_in_path, utc_now_iso};

use super::bundle;
use super::credentials::Runtime;
use super::model::{
    DelegateMode, TaskMeta, TaskStatus, extract_pr_title, lock_path, read_json,
    read_text_if_exists, repo_cache_path, task_dir_path, write_json_atomic,
};

fn round3(seconds: f64) -> f64 {
    (seconds * 1000.0).round() / 1000.0
}

struct Worker<'a> {
    cfg: &'a Config,
    msb: &'a Msb<'a>,
    task_id: String,
    tdir: PathBuf,
    meta_path: PathBuf,
    log_path: PathBuf,
    meta: TaskMeta,
    finished: bool,
    runtime: Option<Runtime>,
}

struct Delivery<'a> {
    bare_path: &'a Path,
    work_dir: &'a Path,
    base: &'a str,
    branch: &'a str,
    prompt_text: &'a str,
    output_path: &'a Path,
    agent_rc: i32,
}

type DeliveryDecision = (TaskStatus, Option<&'static str>, Option<String>);

impl Drop for Worker<'_> {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        self.meta.status = TaskStatus::Failed;
        self.meta.reason = Some("worker_crashed".to_string());
        self.meta.finished_at = Some(utc_now_iso());
        let _ = write_json_atomic(&self.meta_path, &self.meta);
    }
}

impl<'a> Worker<'a> {
    fn log(&self, message: &str) -> Result<()> {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path)?;
        writeln!(file, "[{}] {message}", utc_now_iso())?;
        Ok(())
    }

    fn save(&self) -> Result<()> {
        write_json_atomic(&self.meta_path, &self.meta)
    }

    fn finish(
        &mut self,
        status: TaskStatus,
        reason: Option<&str>,
        pr_url: Option<&str>,
    ) -> Result<i32> {
        self.meta.status = status;
        self.meta.reason = reason.map(str::to_string);
        if let Some(url) = pr_url {
            self.meta.pr_url = Some(url.to_string());
        }
        self.meta.finished_at = Some(utc_now_iso());
        self.save()?;
        self.finished = true;
        self.log(&format!(
            "finish status={status} reason={} pr_url={}",
            reason.unwrap_or("-"),
            pr_url.unwrap_or("-")
        ))?;
        Ok(i32::from(!status.is_success()))
    }

    fn fail(&mut self, reason: &str) -> Result<i32> {
        self.finish(TaskStatus::Failed, Some(reason), None)
    }

    fn run_logged(
        &self,
        program: impl AsRef<OsStr>,
        args: impl IntoIterator<Item = impl AsRef<OsStr>>,
        cwd: Option<&Path>,
    ) -> Result<Output> {
        let args: Vec<OsString> = args
            .into_iter()
            .map(|arg| arg.as_ref().to_os_string())
            .collect();
        let program = program.as_ref();
        let mut command = Command::new(program);
        command.args(&args);
        if let Some(runtime) = &self.runtime {
            runtime.authenticate(&mut command);
        }
        if let Some(directory) = cwd {
            command.current_dir(directory);
        }
        let mut output = command.output()?;
        if let Some(runtime) = &self.runtime {
            for bytes in [&mut output.stdout, &mut output.stderr] {
                *bytes = runtime.redact(&String::from_utf8_lossy(bytes)).into_bytes();
            }
        }
        let joined = std::iter::once(program.to_string_lossy())
            .chain(args.iter().map(|arg| arg.to_string_lossy()))
            .collect::<Vec<_>>()
            .join(" ");
        if !output.stdout.is_empty() {
            let text = String::from_utf8_lossy(&output.stdout);
            self.log(&format!("cmd={joined} stdout:\n{}", text.trim_end()))?;
        }
        if !output.stderr.is_empty() {
            let text = String::from_utf8_lossy(&output.stderr);
            self.log(&format!("cmd={joined} stderr:\n{}", text.trim_end()))?;
        }
        Ok(output)
    }

    fn git_in(
        &self,
        dir: &Path,
        args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    ) -> Result<Output> {
        let args: Vec<OsString> = [OsString::from("-C"), dir.as_os_str().to_os_string()]
            .into_iter()
            .chain(args.into_iter().map(|arg| arg.as_ref().to_os_string()))
            .collect();
        self.run_logged("git", args, None)
    }

    fn cleanup_worktree(&self, bare_path: &Path, work_dir: &Path, branch: &str) -> Result<()> {
        let removed = self.git_in(
            bare_path,
            ["worktree", "remove", "--force"]
                .map(OsStr::new)
                .into_iter()
                .chain([work_dir.as_os_str()]),
        )?;
        if !removed.status.success() {
            self.log(&format!(
                "warn: worktree remove failed (rc={})",
                exit_code(&removed.status)
            ))?;
        }
        let deleted = self.git_in(bare_path, ["branch", "-D", branch])?;
        if !deleted.status.success() {
            self.log(&format!(
                "warn: branch delete failed (rc={})",
                exit_code(&deleted.status)
            ))?;
        }
        Ok(())
    }

    fn fetch_phase(
        &self,
        bare_path: &Path,
        work_dir: &Path,
        base: &str,
        branch: &str,
    ) -> Result<Option<&'static str>> {
        let repo = self.meta.repo.as_str();
        if let Some(parent) = bare_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let lock_file = lock_path(bare_path);
        let _lock = match FileLock::acquire(&lock_file, Duration::from_secs(300)) {
            Ok(lock) => lock,
            Err(LockError::Timeout) => {
                self.log(&format!("repo lock timeout: {}", lock_file.display()))?;
                return Ok(Some("fetch_failed"));
            }
            Err(LockError::Io(error)) => return Err(error),
        };
        if !bare_path.is_dir() {
            let tmp = PathBuf::from(format!("{}.tmp-{}", bare_path.display(), self.task_id));
            let _ = fs::remove_dir_all(&tmp);
            let cloned = self.run_logged(
                "git",
                ["clone", "--bare", repo]
                    .map(OsStr::new)
                    .into_iter()
                    .chain([tmp.as_os_str()]),
                None,
            )?;
            if !cloned.status.success() {
                let _ = fs::remove_dir_all(&tmp);
                return Ok(Some("fetch_failed"));
            }
            if let Err(error) = fs::rename(&tmp, bare_path) {
                let _ = fs::remove_dir_all(&tmp);
                return Err(error.into());
            }
        }
        let configured = self.git_in(
            bare_path,
            [
                "config",
                "remote.origin.fetch",
                "+refs/heads/*:refs/remotes/origin/*",
            ],
        )?;
        if !configured.status.success()
            || !self
                .git_in(bare_path, ["fetch", "--prune", "origin"])?
                .status
                .success()
        {
            return Ok(Some("fetch_failed"));
        }
        let base_ref = format!("refs/remotes/origin/{base}");
        if !self
            .git_in(
                bare_path,
                ["rev-parse", "--verify", "-q", base_ref.as_str()],
            )?
            .status
            .success()
        {
            return Ok(Some("base_missing"));
        }
        let origin_base = format!("origin/{base}");
        let added = self.git_in(
            bare_path,
            ["worktree", "add", "--no-track", "-b", branch]
                .map(OsStr::new)
                .into_iter()
                .chain([work_dir.as_os_str(), OsStr::new(&origin_base)]),
        )?;
        if !added.status.success() {
            return Ok(Some("fetch_failed"));
        }
        Ok(None)
    }

    fn run_agent(&mut self, work_dir: &Path, prompt_text: &str, output_path: &Path) -> Result<i32> {
        let exe = std::env::current_exe()?;
        let started = Instant::now();
        let mut command = Command::new(exe);
        command.arg("run").current_dir(work_dir);
        if self.runtime.is_some() {
            command.arg("--runtime-stdin");
        }
        command.args([self.meta.agent.as_str(), "-p", prompt_text]);
        let log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path)?;
        let output = fs::File::create(output_path)?;
        let status = if let Some(runtime) = &self.runtime {
            let mut child = command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;
            bundle::send(&mut child, &runtime.run)?;
            let stdout = child.stdout.take().expect("piped stdout");
            let stderr = child.stderr.take().expect("piped stderr");
            let copied = std::thread::scope(|scope| {
                let errors = scope.spawn(move || runtime.copy_redacted(stderr, log));
                let result = runtime.copy_redacted(stdout, output);
                errors.join().map_err(|_| SbError::msg("日志传输中断"))??;
                result.map_err(SbError::from)
            });
            let status = child.wait()?;
            copied?;
            status
        } else {
            command
                .stdin(Stdio::null())
                .stdout(output)
                .stderr(log)
                .status()?
        };
        let rc = exit_code(&status);
        self.meta.agent_rc = Some(rc);
        self.meta.timings.agent_s = Some(round3(started.elapsed().as_secs_f64()));
        self.save()?;
        self.log(&format!("agent finished rc={rc}"))?;
        Ok(rc)
    }

    fn deliver_pr(&self, delivery: &Delivery<'_>) -> Result<DeliveryDecision> {
        let current = self.git_in(delivery.work_dir, ["rev-parse", "--abbrev-ref", "HEAD"])?;
        let current_branch = String::from_utf8_lossy(&current.stdout).trim().to_string();
        if current_branch != delivery.branch {
            self.log(&format!(
                "error: HEAD is on '{current_branch}', expected '{}'",
                delivery.branch
            ))?;
            return Ok((TaskStatus::Failed, Some("branch_changed"), None));
        }
        let remote_branch = self.git_in(
            delivery.work_dir,
            [
                "ls-remote",
                "--exit-code",
                "--heads",
                "origin",
                delivery.branch,
            ],
        )?;
        if remote_branch.status.success() {
            self.log(&format!(
                "warn: remote branch origin/{} already exists",
                delivery.branch
            ))?;
        }
        let range = format!("origin/{}..refs/heads/{}", delivery.base, delivery.branch);
        let rev_count = self.git_in(delivery.work_dir, ["rev-list", "--count", range.as_str()])?;
        let commit_count: i64 = if rev_count.status.success() {
            String::from_utf8_lossy(&rev_count.stdout)
                .trim()
                .parse()
                .unwrap_or(0)
        } else {
            0
        };
        if commit_count <= 0 {
            let reason = if delivery.agent_rc != 0 {
                "agent_failed"
            } else {
                "no_commits"
            };
            return Ok((TaskStatus::Failed, Some(reason), None));
        }
        let refspec = format!(
            "refs/heads/{}:refs/heads/{}",
            delivery.branch, delivery.branch
        );
        let pushed = self.git_in(delivery.work_dir, ["push", "origin", refspec.as_str()])?;
        if !pushed.status.success() {
            return Ok((TaskStatus::Failed, Some("push_failed"), None));
        }
        let title = extract_pr_title(delivery.prompt_text);
        let output_text = read_text_if_exists(delivery.output_path)?;
        let mut body_parts: Vec<String> = Vec::new();
        if !output_text.trim().is_empty() {
            body_parts.push(output_text.trim().to_string());
        }
        body_parts.push(format!(
            "---\n- Task ID: `{}`\n- Node: `{}`\n- Agent: `{}`\n- Base: `{}`\n- Branch: `{}`",
            self.task_id, self.meta.node, self.meta.agent, delivery.base, delivery.branch
        ));
        let body_path = self.tdir.join("pr-body.md");
        fs::write(&body_path, format!("{}\n", body_parts.join("\n\n")))?;
        let owner_repo = self.meta.owner_repo.as_deref().unwrap_or_default();
        let created = self.run_logged(
            tools::find("gh").ok_or_else(|| SbError::msg("找不到 gh"))?,
            [
                "pr",
                "create",
                "-R",
                owner_repo,
                "--base",
                delivery.base,
                "--head",
                delivery.branch,
                "--title",
                title.as_str(),
                "--body-file",
            ]
            .map(OsStr::new)
            .into_iter()
            .chain([body_path.as_os_str()]),
            Some(delivery.work_dir),
        )?;
        if !created.status.success() {
            return Ok((TaskStatus::Failed, Some("pr_failed"), None));
        }
        let stdout = String::from_utf8_lossy(&created.stdout);
        let pr_url = stdout
            .lines()
            .map(str::trim)
            .rfind(|line| !line.is_empty())
            .unwrap_or("")
            .to_string();
        self.cleanup_worktree(delivery.bare_path, delivery.work_dir, delivery.branch)?;
        Ok((TaskStatus::PrOpened, None, Some(pr_url)))
    }

    fn deliver(&self, delivery: &Delivery<'_>) -> Result<DeliveryDecision> {
        if self.meta.mode == DelegateMode::Report {
            self.cleanup_worktree(delivery.bare_path, delivery.work_dir, delivery.branch)?;
            return Ok(if delivery.agent_rc != 0 {
                (TaskStatus::Failed, Some("agent_failed"), None)
            } else {
                (TaskStatus::Completed, None, None)
            });
        }
        self.deliver_pr(delivery)
    }

    fn run(mut self) -> Result<i32> {
        self.meta.status = TaskStatus::Running;
        self.meta.started_at = Some(utc_now_iso());
        self.save()?;
        self.log(&format!(
            "worker start id={} mode={} agent={} repo={}",
            self.task_id, self.meta.mode, self.meta.agent, self.meta.repo
        ))?;
        if find_in_path("git").is_none() {
            self.log("missing git")?;
            return self.fail("env_missing");
        }
        if let Err(error) = self.msb.bin() {
            self.log(&format!("missing msb: {error}"))?;
            return self.fail("env_missing");
        }
        if self.meta.mode == DelegateMode::Pr && tools::find("gh").is_none() {
            self.log("missing gh")?;
            return self.fail("env_missing");
        }

        let bare_path = repo_cache_path(
            &self.cfg.delegate_root_dir,
            &self.meta.repo,
            self.meta.owner_repo.as_deref(),
        );
        let work_dir = self.tdir.join("work");
        let base = self.meta.base.clone();
        let branch = self.meta.branch.clone();

        let fetch_started = Instant::now();
        let fetch_reason = self.fetch_phase(&bare_path, &work_dir, &base, &branch)?;
        self.meta.timings.fetch_s = Some(round3(fetch_started.elapsed().as_secs_f64()));
        if let Some(reason) = fetch_reason {
            return self.fail(reason);
        }
        self.save()?;

        let prompt_text = read_text_if_exists(&self.tdir.join("prompt.md"))?;
        let output_path = self.tdir.join("output.md");
        let agent_rc = self.run_agent(&work_dir, &prompt_text, &output_path)?;

        let deliver_started = Instant::now();
        let (status, reason, pr_url) = self.deliver(&Delivery {
            bare_path: &bare_path,
            work_dir: &work_dir,
            base: &base,
            branch: &branch,
            prompt_text: &prompt_text,
            output_path: &output_path,
            agent_rc,
        })?;
        self.meta.timings.deliver_s = Some(round3(deliver_started.elapsed().as_secs_f64()));
        self.finish(status, reason, pr_url.as_deref())
    }
}

pub(super) fn run_worker(
    cfg: &Config,
    msb: &Msb,
    task_id: &str,
    runtime: Option<Runtime>,
) -> Result<i32> {
    let tdir = task_dir_path(cfg, task_id)?;
    let meta_path = tdir.join("meta.json");
    if !meta_path.is_file() {
        bail!("任务不存在: {task_id}");
    }
    let meta: TaskMeta = read_json(&meta_path)?;
    let worker = Worker {
        cfg,
        msb,
        task_id: task_id.to_string(),
        log_path: tdir.join("log"),
        tdir,
        meta_path,
        meta,
        finished: false,
        runtime,
    };
    worker.run()
}
