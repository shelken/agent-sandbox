use std::io::{self, IsTerminal};
use std::path::Path;
use std::process::Command as ProcessCommand;
use std::time::UNIX_EPOCH;

use clap::error::ErrorKind;
use clap::{CommandFactory, Parser, Subcommand};

use crate::bail;
use crate::config::{Config, GUEST_CONTEXTS_DIR, GUEST_LAUNCHER, VM_NAME};
use crate::delegate::{self, nodes};
use crate::error::Result;
use crate::obs::Tracer;
use crate::policy::approval::ApprovalState;
use crate::policy::{self, Plan, approval};
use crate::runtime::msb::Msb;
use crate::runtime::{self, CountError, mirror, sync};
use crate::util::{SigintGuard, output_detail, random_u64};

#[derive(Parser)]
#[command(
    name = "sb",
    version,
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
    /// 创建或启动本机主 VM，或准备远端执行节点
    Up {
        #[arg(long, help = "检查远端工具并按需安装，不启动远端 VM")]
        node: Option<String>,
    },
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
        #[arg(long, hide = true)]
        runtime_stdin: bool,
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

fn report_parse_error(err: clap::Error) -> i32 {
    match err.kind() {
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
            let _ = err.print();
            0
        }
        // 兼容旧版 py/sb/cli.py：用法错误统一退出 1 而非 clap 默认的 2
        _ => {
            let _ = err.print();
            1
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
        Ok(output) => Some(output_detail(&output)),
        Err(error) => Some(error.to_string()),
    };
    if let Some(error) = error {
        eprintln!("[sb] 警告: 本地快照失败，本次没有误删兜底: {error}");
    }
}

fn stage_imports(msb: &Msb, ctx_id: &str, plan: &Plan) -> Result<()> {
    let directory = format!("{GUEST_CONTEXTS_DIR}/{ctx_id}");
    let start = format!("{directory}/starting");
    let mkdir = [
        "exec",
        VM_NAME,
        "--",
        "bash",
        "-c",
        "mkdir -p \"${@:2}\" && touch \"$1\"",
        "_",
        start.as_str(),
    ]
    .map(String::from)
    .into_iter()
    .chain(
        plan.imports
            .iter()
            .map(|import| format!("{directory}/imports/{}", import.stage)),
    );
    let result = msb.must(mkdir, false).and_then(|()| {
        for import in &plan.imports {
            let name = import.target.rsplit('/').next().unwrap_or(&import.target);
            let destination = format!("{VM_NAME}:{directory}/imports/{}/{name}", import.stage);
            msb.must(["copy", import.src.as_str(), destination.as_str()], true)?;
        }
        let target = format!("{directory}/imports");
        msb.must(
            [
                "exec",
                VM_NAME,
                "--",
                "chmod",
                "-R",
                "u+rwX,go-rwx",
                target.as_str(),
            ],
            false,
        )
    });
    if result.is_err() {
        let _ = msb.capture(["exec", VM_NAME, "--", "rm", "-rf", directory.as_str()]);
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
    msb.run(["doctor"], false)
}

fn down(cfg: &Config, msb: &Msb, rest: Vec<String>) -> Result<i32> {
    let _lock = runtime::lifecycle_lock(cfg, "停止")?;
    eprintln!("[sb] 正在停止主 VM {VM_NAME}...");
    msb.run(
        ["stop", VM_NAME]
            .into_iter()
            .chain(rest.iter().map(String::as_str)),
        false,
    )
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
    msb.run(
        ["rm", "--force", VM_NAME]
            .into_iter()
            .chain(rest.iter().map(String::as_str)),
        false,
    )
}

fn plan_command(cfg: &Config, tracer: &Tracer, json: bool) -> Result<i32> {
    let plan = plan_for_cfg(cfg, tracer)?;
    if json {
        let mut value = serde_json::to_value(&plan)?;
        value["approval"] = serde_json::to_value(approval::state(cfg, &plan.project_root)?)?;
        println!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        println!("{}", approval::render(cfg, &plan)?);
    }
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
    let mut msb_args: Vec<String> = ["exec", VM_NAME].map(String::from).to_vec();
    if tty || (stdin_tty && stdout_tty) {
        msb_args.push(String::from("-t"));
        if let Ok(colorterm) = std::env::var("COLORTERM")
            && !colorterm.is_empty()
        {
            msb_args.extend([String::from("-e"), format!("COLORTERM={colorterm}")]);
        }
    } else if stdin_tty {
        msb_args.extend(["--stream", "--no-stdin"].map(String::from));
    } else {
        msb_args.push(String::from("--stream"));
    }
    let cwd = std::env::current_dir()?.to_string_lossy().into_owned();
    let plan = plan_for_cfg(cfg, tracer)?;
    if approval::state(cfg, &plan.project_root)? == ApprovalState::Unapproved {
        bail!("{}/.sandbox.yaml 未批准，或批准后已变更", plan.project_root);
    }
    msb.ensure_installed()?;
    host_snapshot(cfg);
    let now = UNIX_EPOCH.elapsed().unwrap_or_default().as_secs();
    let ctx_id = format!("ctx_{now}_{}", random_u64());
    runtime::ensure(cfg, msb)?;
    // 在 stage_imports 前安装 guard：Ctrl-C 打断 msb copy 后仍能执行完清理再退出
    let guard = SigintGuard::install();
    if !plan.imports.is_empty() {
        if let Err(error) = stage_imports(msb, &ctx_id, &plan) {
            if guard.interrupted() {
                return Ok(130);
            }
            return Err(error);
        }
        if guard.interrupted() {
            let _ = msb.capture([
                "exec",
                VM_NAME,
                "--",
                "rm",
                "-rf",
                &format!("{GUEST_CONTEXTS_DIR}/{ctx_id}"),
            ]);
            return Ok(130);
        }
    }
    msb_args.extend(mirror::exec_env_args(cfg)?);
    let payload = serde_json::to_string(&plan)?;
    msb_args.extend(["--", "bash", GUEST_LAUNCHER].map(String::from));
    msb_args.extend([ctx_id, payload, cwd]);
    msb_args.extend(args);
    let _guard = guard;
    msb.run(&msb_args, false)
}

pub fn run(argv: Vec<String>) -> i32 {
    // 兼容旧版 py/sb/cli.py：裸 sb delegate 打印 delegate 帮助并退出 0，裸 sb 退出 1
    let non_debug: Vec<&str> = argv
        .iter()
        .map(String::as_str)
        .filter(|arg| *arg != "--debug")
        .collect();
    if non_debug == ["delegate"] {
        let mut root = Cli::command();
        root.build();
        if let Some(sub) = root.find_subcommand_mut("delegate") {
            let _ = sub.print_help();
        }
        return 0;
    }
    let cli =
        match Cli::try_parse_from(std::iter::once("sb".to_string()).chain(argv.iter().cloned())) {
            Ok(cli) => cli,
            Err(err) => return report_parse_error(err),
        };
    let tracer = Tracer::new(cli.debug);
    tracer.event("command", "start");
    let outcome = (|| -> Result<i32> {
        let cfg = tracer.span("config", "load", Config::load)?;
        let msb = Msb::new(&cfg);
        match cli.command {
            Command::Doctor => doctor(&cfg, &msb),
            Command::Up { node: Some(node) } if !delegate::remote::is_local_node(&node) => {
                delegate::up(&node, &tracer)?;
                eprintln!("[sb] 节点 {node} 已就绪");
                Ok(0)
            }
            Command::Up { .. } => {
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
            Command::Run {
                runtime_stdin: true,
                tty,
                cmd,
            } => {
                let context: delegate::bundle::RunContext = delegate::bundle::read_stdin()?;
                let mut cfg = cfg;
                context.apply(&mut cfg)?;
                let msb = Msb::for_dispatch(&cfg, &context.secrets);
                run_cmd(&cfg, &msb, &tracer, tty, cmd)
            }
            Command::Run { tty, cmd, .. } => run_cmd(&cfg, &msb, &tracer, tty, cmd),
            Command::Shell { args } => run_cmd(
                &cfg,
                &msb,
                &tracer,
                true,
                std::iter::once(String::from("bash")).chain(args).collect(),
            ),
            Command::Delegate { command } => delegate::cmd_delegate(&cfg, &tracer, command),
            Command::Nodes(args) => nodes::cmd_nodes(&cfg, &msb, &tracer, args),
            Command::Gc(args) => nodes::cmd_gc(&cfg, args),
            Command::InternalDelegate { command } => delegate::cmd_internal(&cfg, &msb, command),
            Command::InternalNode { command } => nodes::cmd_internal(&cfg, &msb, command),
        }
    })();
    outcome
        .inspect_err(|error| eprintln!("[-] 错误: {error}"))
        .unwrap_or(1)
}
