use std::io::{self, IsTerminal};
use std::path::Path;
use std::process::Command as ProcessCommand;
use std::time::UNIX_EPOCH;

use clap::{Parser, Subcommand};

use crate::bail;
use crate::config::{Config, GUEST_CONTEXTS_DIR, GUEST_LAUNCHER, VM_NAME};
use crate::delegate::{self, nodes};
use crate::error::Result;
use crate::obs::Tracer;
use crate::policy::approval::ApprovalState;
use crate::policy::{self, Plan, approval};
use crate::runtime::msb::{Msb, strs};
use crate::runtime::{self, CountError, mirror, sync};
use crate::util::{exit_code, random_hex};

#[derive(Parser)]
#[command(
    name = "sb",
    about = "基于 microsandbox 的宿主沙箱管理 CLI",
    subcommand_required = true,
    arg_required_else_help = true
)]
struct Cli {
    #[arg(
        long,
        global = true,
        help = "向 stderr 输出阶段调试轨迹（也可用 SB_DEBUG=1）"
    )]
    debug: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 检查 Git、全局配置和 microsandbox 宿主环境
    Doctor,
    /// 创建或启动主 VM，已运行且上限一致则复用
    Up,
    /// 停止主 VM
    Down {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// 删除主 VM 并保留数据卷
    Rm {
        #[arg(short = 'f', long)]
        force: bool,

        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// 补齐沙箱内的 mise 工具与 OMP 插件
    Sync,
    /// 查看主 VM 状态、规格与能力上限
    Status,
    /// 显示当前项目的授权与批准状态
    Plan {
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// 批准当前项目的 .sandbox.yaml
    Trust,
    /// 在当前项目执行上下文内运行命令
    Run {
        #[arg(short = 't')]
        tty: bool,

        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        cmd: Vec<String>,
    },
    /// 进入当前项目执行上下文的交互式 Bash shell
    Shell {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// 向节点委派后台沙箱任务
    Delegate {
        #[command(subcommand)]
        command: delegate::DelegateCommand,
    },
    /// 查看本机与远端节点的 VM、委派任务与磁盘占用
    Nodes(nodes::NodesArgs),
    /// 清理节点上过期的委派任务与仓库缓存
    Gc(nodes::GcArgs),
    #[command(name = "_delegate", hide = true)]
    InternalDelegate {
        #[command(subcommand)]
        command: delegate::InternalDelegateCommand,
    },
    #[command(name = "_node", hide = true)]
    InternalNode {
        #[command(subcommand)]
        command: nodes::InternalNodeCommand,
    },
}

struct SigintGuard {
    old: libc::sigaction,
}

extern "C" fn ignore_sigint(_: libc::c_int) {}

impl SigintGuard {
    fn install() -> Self {
        // 不能用 SIG_IGN：它会被 exec 继承，导致沙箱内子进程无法被 Ctrl-C 中断。
        unsafe {
            // SAFETY: sigaction 结构体由 libc 初始化与读取，作用域内指针均有效。
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = ignore_sigint as *const () as usize;
            libc::sigemptyset(&mut action.sa_mask);
            action.sa_flags = 0;
            let mut old: libc::sigaction = std::mem::zeroed();
            libc::sigaction(libc::SIGINT, &action, &mut old);
            Self { old }
        }
    }
}

impl Drop for SigintGuard {
    fn drop(&mut self) {
        // SAFETY: self.old 来自 install 时 libc::sigaction 的有效快照。
        unsafe {
            libc::sigaction(libc::SIGINT, &self.old, std::ptr::null_mut());
        }
    }
}

fn plan_for_cfg(cfg: &Config, tracer: &Tracer) -> Result<Plan> {
    let cwd = std::env::current_dir()?.to_string_lossy().into_owned();
    tracer.span("plan", &cwd, || {
        policy::resolve_plan(&cwd, &cfg.ceiling, &cfg.home, &cfg.config_source)
    })
}

fn host_snapshot(cfg: &Config) {
    let Some((command, args)) = cfg.snapshot_cmd.split_first() else {
        return;
    };
    let error = match ProcessCommand::new(command).args(args).output() {
        Ok(output) if output.status.success() => None,
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            Some(if !stderr.is_empty() {
                stderr
            } else if !stdout.is_empty() {
                stdout
            } else {
                format!("退出码 {}", exit_code(&output.status))
            })
        }
        Err(error) => Some(error.to_string()),
    };
    if let Some(error) = error {
        eprintln!("[sb] 警告: 本地快照失败，本次没有误删兜底: {error}");
    }
}

fn exec_args(args: &[&str]) -> Vec<String> {
    let mut output = strs(&["exec", VM_NAME, "--"]);
    output.extend(strs(args));
    output
}

fn stage_imports(msb: &Msb, ctx_id: &str, plan: &Plan) -> Result<()> {
    let directory = format!("{GUEST_CONTEXTS_DIR}/{ctx_id}");
    let start = format!("{directory}/starting");
    let mut mkdir = exec_args(&[
        "bash",
        "-c",
        "mkdir -p \"${@:2}\" && touch \"$1\"",
        "_",
        &start,
    ]);
    mkdir.extend(
        plan.imports
            .iter()
            .map(|import| format!("{directory}/imports/{}", import.stage)),
    );
    let result = msb.must(&mkdir, false).and_then(|()| {
        for import in &plan.imports {
            let name = import.target.rsplit('/').next().unwrap_or(&import.target);
            let destination = format!("{VM_NAME}:{directory}/imports/{}/{name}", import.stage);
            msb.must(&strs(&["copy", &import.src, &destination]), true)?;
        }
        let target = format!("{directory}/imports");
        msb.must(&exec_args(&["chmod", "-R", "u+rwX,go-rwx", &target]), false)
    });
    if result.is_err() {
        let _ = msb.capture(&exec_args(&["rm", "-rf", &directory]));
    }
    result
}

fn doctor(cfg: &Config, msb: &Msb) -> Result<i32> {
    let output = ProcessCommand::new("git").arg("--version").output();
    if !output.is_ok_and(|output| output.status.success()) {
        bail!("找不到 Git 或 Git 不可用，请检查安装");
    }
    println!("配置: {}", cfg.config_source);
    println!("挂载根: {}", cfg.ceiling.mount_roots.join(", "));
    msb.ensure_installed()?;
    msb.run(&strs(&["doctor"]), false)
}

fn down(cfg: &Config, msb: &Msb, rest: Vec<String>) -> Result<i32> {
    let _lock = runtime::lifecycle_lock(cfg, "停止")?;
    eprintln!("[sb] 正在停止主 VM {VM_NAME}...");
    let args = [strs(&["stop", VM_NAME]), rest].concat();
    msb.run(&args, false)
}

fn remove(cfg: &Config, msb: &Msb, force: bool, rest: Vec<String>) -> Result<i32> {
    let _lock = runtime::lifecycle_lock(cfg, "删除")?;
    if !force {
        match runtime::count_contexts(msb) {
            Ok(0) => {}
            Ok(count) => bail!("主 VM {VM_NAME} 有 {count} 个上下文在运行，拒绝删除"),
            Err(CountError::Busy(error)) => {
                bail!("无法确认主 VM {VM_NAME} 是否有上下文在运行，拒绝删除: {error}")
            }
            Err(CountError::Other(error)) => return Err(error),
        }
    }
    eprintln!("[sb] 正在删除主 VM {VM_NAME} (保留数据卷)...");
    let args = [strs(&["rm", "--force", VM_NAME]), rest].concat();
    msb.run(&args, false)
}

fn plan_command(cfg: &Config, tracer: &Tracer, json: bool) -> Result<i32> {
    let plan = plan_for_cfg(cfg, tracer)?;
    let mut value = serde_json::to_value(&plan)?;
    value["approval"] = serde_json::to_value(approval::state(cfg, &plan.project_root)?)?;
    let text = if json {
        serde_json::to_string_pretty(&value)?
    } else {
        approval::render(cfg, &plan)?
    };
    println!("{text}");
    Ok(0)
}

fn trust(cfg: &Config, tracer: &Tracer) -> Result<i32> {
    let plan = plan_for_cfg(cfg, tracer)?;
    let yaml = Path::new(&plan.project_root).join(".sandbox.yaml");
    if !yaml.is_file() {
        println!("[sb] {} 没有 .sandbox.yaml，不需要批准", plan.project_root);
        return Ok(0);
    }
    let hash = approval::approve(cfg, &plan.project_root)?;
    println!("{}", approval::render(cfg, &plan)?);
    let short = &hash[..12];
    println!("[+] 已批准 {}/.sandbox.yaml ({short})", plan.project_root);
    Ok(0)
}

fn sync_command(cfg: &Config, msb: &Msb, tracer: &Tracer) -> Result<i32> {
    msb.ensure_installed()?;
    tracer.span("vm", "prepare", || runtime::prepare(cfg))?;
    runtime::ensure_running(cfg, msb)?;
    eprintln!("[sb] 正在沙箱 {VM_NAME} 内执行工具与插件补齐 (sb sync)...");
    sync::run_locked(cfg, msb, false)
}

fn run_cmd(cfg: &Config, msb: &Msb, tracer: &Tracer, tty: bool, args: Vec<String>) -> Result<i32> {
    if args.is_empty() {
        bail!("sb run 需要提供待执行的命令。示例: sb run git status");
    }
    let stdin_tty = io::stdin().is_terminal();
    let stdout_tty = io::stdout().is_terminal();
    let mut terminal = if tty || (stdin_tty && stdout_tty) {
        strs(&["-t"])
    } else if stdin_tty {
        strs(&["--stream", "--no-stdin"])
    } else {
        strs(&["--stream"])
    };
    let cwd = std::env::current_dir()?.to_string_lossy().into_owned();
    let plan = plan_for_cfg(cfg, tracer)?;
    if approval::state(cfg, &plan.project_root)? == ApprovalState::Unapproved {
        bail!("{}/.sandbox.yaml 未批准，或批准后已变更", plan.project_root);
    }
    msb.ensure_installed()?;
    host_snapshot(cfg);
    let now = UNIX_EPOCH.elapsed().unwrap_or_default().as_secs();
    let ctx_id = format!(
        "ctx_{now}_{}",
        u64::from_str_radix(&random_hex(8), 16).unwrap_or(0)
    );
    runtime::ensure(cfg, msb)?;
    if !plan.imports.is_empty() {
        stage_imports(msb, &ctx_id, &plan)?;
    }
    if terminal.len() == 1
        && terminal[0] == "-t"
        && let Ok(colorterm) = std::env::var("COLORTERM")
        && !colorterm.is_empty()
    {
        terminal.extend(strs(&["-e", &format!("COLORTERM={colorterm}")]));
    }
    let mut msb_args = strs(&["exec", VM_NAME]);
    msb_args.extend(terminal);
    msb_args.extend(mirror::exec_env_args(cfg)?);
    let payload = policy::to_json(&plan)?;
    msb_args.extend(strs(&["--", "bash", GUEST_LAUNCHER]));
    msb_args.extend([ctx_id, payload, cwd]);
    msb_args.extend(args);
    let _guard = SigintGuard::install();
    msb.run(&msb_args, false)
}

pub fn run(argv: Vec<String>) -> i32 {
    let cli = match Cli::try_parse_from(std::iter::once("sb".to_string()).chain(argv)) {
        Ok(cli) => cli,
        Err(err) => {
            let _ = err.print();
            return err.exit_code();
        }
    };
    let tracer = Tracer::new(cli.debug);
    tracer.event("command", "start");
    let outcome = (|| -> Result<i32> {
        let cfg = tracer.span("config", "load", Config::load)?;
        let msb = Msb::new(&cfg);
        match cli.command {
            Command::Doctor => doctor(&cfg, &msb),
            Command::Up => {
                msb.ensure_installed()?;
                tracer.span("vm", "ensure", || runtime::ensure(&cfg, &msb))?;
                Ok(0)
            }
            Command::Down { args } => down(&cfg, &msb, args),
            Command::Rm { force, args } => remove(&cfg, &msb, force, args),
            Command::Status => {
                let report =
                    tracer.span("status", "report", || runtime::status_report(&cfg, &msb))?;
                println!("{report}");
                Ok(0)
            }
            Command::Plan { json } => plan_command(&cfg, &tracer, json),
            Command::Trust => trust(&cfg, &tracer),
            Command::Sync => sync_command(&cfg, &msb, &tracer),
            Command::Run { tty, cmd } => run_cmd(&cfg, &msb, &tracer, tty, cmd),
            Command::Shell { args } => {
                let mut cmd = strs(&["bash"]);
                cmd.extend(args);
                run_cmd(&cfg, &msb, &tracer, true, cmd)
            }
            Command::Delegate { command } => delegate::cmd_delegate(&cfg, &msb, command),
            Command::Nodes(args) => nodes::cmd_nodes(&cfg, &msb, args),
            Command::Gc(args) => nodes::cmd_gc(&cfg, &msb, args),
            Command::InternalDelegate { command } => delegate::cmd_internal(&cfg, &msb, command),
            Command::InternalNode { command } => nodes::cmd_internal(&cfg, &msb, command),
        }
    })();
    outcome
        .inspect_err(|error| eprintln!("[-] 错误: {error}"))
        .unwrap_or(1)
}
