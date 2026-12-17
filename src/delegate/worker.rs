use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use crate::bail;
use crate::config::Config;
use crate::error::Result;
use crate::runtime::locks::{FileLock, LockError};
use crate::runtime::msb::Msb;
use crate::util::{exit_code, find_in_path, utc_now_iso};

use super::{
    TaskMeta, extract_pr_title, lock_path, read_json, read_text_if_exists, repo_cache_path,
    task_dir_path, write_json_atomic,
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

impl Drop for Worker<'_> {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        self.meta.status = "failed".to_string();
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

    fn finish(&mut self, status: &str, reason: Option<&str>, pr_url: Option<&str>) -> Result<i32> {
        self.meta.status = status.to_string();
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
        Ok(i32::from(!matches!(status, "pr_opened" | "completed")))
    }

    fn fail(&mut self, reason: &str) -> Result<i32> {
        self.finish("failed", Some(reason), None)
    }

    fn run_logged(&self, program: &str, args: &[&str], cwd: Option<&Path>) -> Result<Output> {
        let mut command = Command::new(program);
        command.args(args);
        if let Some(directory) = cwd {
            command.current_dir(directory);
        }
        let output = command.output()?;
        let joined = std::iter::once(program)
            .chain(args.iter().copied())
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

    fn git(&self, args: &[&str]) -> Result<Output> {
        self.run_logged("git", args, None)
    }

    fn cleanup_worktree(&self, bare_path: &Path, work_dir: &Path, branch: &str) -> Result<()> {
        let bare = bare_path.to_string_lossy().into_owned();
        let work = work_dir.to_string_lossy().into_owned();
        let removed = self.git(&["-C", &bare, "worktree", "remove", "--force", &work])?;
        if !removed.status.success() {
            self.log(&format!(
                "warn: worktree remove failed (rc={})",
                exit_code(&removed.status)
            ))?;
        }
        let deleted = self.git(&["-C", &bare, "branch", "-D", branch])?;
        if !deleted.status.success() {
            self.log(&format!(
                "warn: branch delete failed (rc={})",
                exit_code(&deleted.status)
            ))?;
        }
        Ok(())
    }

    fn fetch_phase(
        &mut self,
        bare_path: &Path,
        work_dir: &Path,
        base: &str,
        branch: &str,
    ) -> Result<Option<i32>> {
        let repo = self.meta.repo.clone();
        let bare = bare_path.to_string_lossy().into_owned();
        let work = work_dir.to_string_lossy().into_owned();
        if let Some(parent) = bare_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let lock_file = lock_path(bare_path);
        let _lock = match FileLock::acquire(&lock_file, Duration::from_secs(300)) {
            Ok(lock) => lock,
            Err(LockError::Timeout) => {
                self.log(&format!("repo lock timeout: {}", lock_file.display()))?;
                return Ok(Some(self.fail("fetch_failed")?));
            }
            Err(LockError::Io(error)) => return Err(error),
        };
        if !bare_path.is_dir() {
            let tmp = PathBuf::from(format!("{}.tmp-{}", bare_path.display(), self.task_id));
            let tmp_text = tmp.to_string_lossy().into_owned();
            let _ = fs::remove_dir_all(&tmp);
            if !self
                .git(&["clone", "--bare", &repo, &tmp_text])?
                .status
                .success()
            {
                let _ = fs::remove_dir_all(&tmp);
                return Ok(Some(self.fail("fetch_failed")?));
            }
            if let Err(error) = fs::rename(&tmp, bare_path) {
                let _ = fs::remove_dir_all(&tmp);
                return Err(error.into());
            }
        }
        let configured = self.git(&[
            "-C",
            &bare,
            "config",
            "remote.origin.fetch",
            "+refs/heads/*:refs/remotes/origin/*",
        ])?;
        if !configured.status.success()
            || !self
                .git(&["-C", &bare, "fetch", "--prune", "origin"])?
                .status
                .success()
        {
            return Ok(Some(self.fail("fetch_failed")?));
        }
        let base_ref = format!("refs/remotes/origin/{base}");
        if !self
            .git(&["-C", &bare, "rev-parse", "--verify", "-q", &base_ref])?
            .status
            .success()
        {
            return Ok(Some(self.fail("base_missing")?));
        }
        let origin_base = format!("origin/{base}");
        let added = self.git(&[
            "-C",
            &bare,
            "worktree",
            "add",
            "--no-track",
            "-b",
            branch,
            &work,
            &origin_base,
        ])?;
        if !added.status.success() {
            return Ok(Some(self.fail("fetch_failed")?));
        }
        Ok(None)
    }

    fn run_agent(&mut self, work_dir: &Path, prompt_text: &str, output_path: &Path) -> Result<i32> {
        let exe = std::env::current_exe()?;
        let output_file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(output_path)?;
        let error_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path)?;
        let started = Instant::now();
        let status = Command::new(exe)
            .args(["run", &self.meta.agent, "-p", prompt_text])
            .current_dir(work_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::from(output_file))
            .stderr(Stdio::from(error_file))
            .status()?;
        let rc = exit_code(&status);
        self.meta.agent_rc = Some(rc);
        self.meta.timings.agent_s = Some(round3(started.elapsed().as_secs_f64()));
        self.save()?;
        self.log(&format!("agent finished rc={rc}"))?;
        Ok(rc)
    }

    fn deliver_pr(&mut self, delivery: &Delivery<'_>) -> Result<i32> {
        let work = delivery.work_dir.to_string_lossy().into_owned();
        let current = self.git(&["-C", &work, "rev-parse", "--abbrev-ref", "HEAD"])?;
        let current_branch = String::from_utf8_lossy(&current.stdout).trim().to_string();
        if current_branch != delivery.branch {
            self.log(&format!(
                "error: HEAD is on '{current_branch}', expected '{}'",
                delivery.branch
            ))?;
            return self.fail("branch_changed");
        }
        let remote_branch = self.git(&[
            "-C",
            &work,
            "ls-remote",
            "--exit-code",
            "--heads",
            "origin",
            delivery.branch,
        ])?;
        if remote_branch.status.success() {
            self.log(&format!(
                "warn: remote branch origin/{} already exists",
                delivery.branch
            ))?;
        }
        let range = format!("origin/{}..refs/heads/{}", delivery.base, delivery.branch);
        let rev_count = self.git(&["-C", &work, "rev-list", "--count", &range])?;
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
            return self.fail(reason);
        }
        let refspec = format!(
            "refs/heads/{}:refs/heads/{}",
            delivery.branch, delivery.branch
        );
        let pushed = self.git(&["-C", &work, "push", "origin", &refspec])?;
        if !pushed.status.success() {
            return self.fail("push_failed");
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
        let owner_repo = self.meta.owner_repo.clone().unwrap_or_default();
        let body_text = body_path.to_string_lossy().into_owned();
        let created = self.run_logged(
            "gh",
            &[
                "pr",
                "create",
                "-R",
                &owner_repo,
                "--base",
                delivery.base,
                "--head",
                delivery.branch,
                "--title",
                &title,
                "--body-file",
                &body_text,
            ],
            Some(delivery.work_dir),
        )?;
        if !created.status.success() {
            return self.fail("pr_failed");
        }
        let stdout = String::from_utf8_lossy(&created.stdout);
        let pr_url = stdout
            .lines()
            .map(str::trim)
            .rfind(|line| !line.is_empty())
            .unwrap_or("")
            .to_string();
        self.cleanup_worktree(delivery.bare_path, delivery.work_dir, delivery.branch)?;
        self.finish("pr_opened", None, Some(&pr_url))
    }

    fn deliver(&mut self, delivery: &Delivery<'_>) -> Result<i32> {
        if self.meta.mode == "report" {
            self.cleanup_worktree(delivery.bare_path, delivery.work_dir, delivery.branch)?;
            if delivery.agent_rc != 0 {
                return self.finish("failed", Some("agent_failed"), None);
            }
            return self.finish("completed", None, None);
        }
        self.deliver_pr(delivery)
    }

    fn run(mut self) -> Result<i32> {
        self.meta.status = "running".to_string();
        self.meta.started_at = Some(utc_now_iso());
        self.save()?;
        self.log(&format!(
            "worker start id={} mode={} agent={} repo={}",
            self.task_id, self.meta.mode, self.meta.agent, self.meta.repo
        ))?;
        if find_in_path("git").is_none() {
            self.log("missing git")?;
            return self.finish("failed", Some("env_missing"), None);
        }
        if let Err(error) = self.msb.bin() {
            self.log(&format!("missing msb: {error}"))?;
            return self.finish("failed", Some("env_missing"), None);
        }
        if self.meta.mode == "pr" && find_in_path("gh").is_none() {
            self.log("missing gh")?;
            return self.finish("failed", Some("env_missing"), None);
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
        let fetch_outcome = self.fetch_phase(&bare_path, &work_dir, &base, &branch);
        self.meta.timings.fetch_s = Some(round3(fetch_started.elapsed().as_secs_f64()));
        self.save()?;
        if let Some(code) = fetch_outcome? {
            return Ok(code);
        }

        let prompt_text = read_text_if_exists(&self.tdir.join("prompt.md"))?;
        let output_path = self.tdir.join("output.md");
        let agent_rc = self.run_agent(&work_dir, &prompt_text, &output_path)?;

        let deliver_started = Instant::now();
        let outcome = self.deliver(&Delivery {
            bare_path: &bare_path,
            work_dir: &work_dir,
            base: &base,
            branch: &branch,
            prompt_text: &prompt_text,
            output_path: &output_path,
            agent_rc,
        });
        if self.meta.timings.deliver_s.is_none() {
            self.meta.timings.deliver_s = Some(round3(deliver_started.elapsed().as_secs_f64()));
            self.save()?;
        }
        outcome
    }
}

pub fn run_worker(cfg: &Config, msb: &Msb, task_id: &str) -> Result<i32> {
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
    };
    worker.run()
}
