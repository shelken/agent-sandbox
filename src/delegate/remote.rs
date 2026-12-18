use std::ffi::CStr;
use std::io::{self, Write};
use std::os::fd::AsFd;
use std::process::{Command, Output, Stdio};
use std::thread;

use serde::de::DeserializeOwned;

use crate::bail;
use crate::error::Result;
use crate::util::{exit_code, output_detail, shell_quote};

const REMOTE_PATH_INIT: &str = concat!(
    "_lp=\"\"; ",
    "if [ -n \"${SHELL:-}\" ] && [ -x \"${SHELL}\" ]; then ",
    "_lp=\"$(\"${SHELL}\" -lc 'env' 2>/dev/null | sed -n 's/^PATH=//p' | tail -n 1 || true)\"; ",
    "fi; ",
    "export PATH=\"${_lp:+$_lp:}$HOME/.local/share/mise/shims:$HOME/.local/bin:$HOME/.nix-profile/bin:/etc/profiles/per-user/${USER:-$(id -un)}/bin:/run/current-system/sw/bin:/nix/var/nix/profiles/default/bin:/opt/homebrew/bin:/usr/local/bin:$PATH\""
);

pub fn local_short_hostname() -> String {
    let mut buffer = [0 as libc::c_char; 256];
    if unsafe { libc::gethostname(buffer.as_mut_ptr(), buffer.len()) } != 0 {
        return String::new();
    }
    buffer[buffer.len() - 1] = 0;
    let hostname = unsafe { CStr::from_ptr(buffer.as_ptr()) }.to_string_lossy();
    hostname.split('.').next().unwrap_or("").to_string()
}

pub fn is_local_node(node: &str) -> bool {
    node == "local" || node == local_short_hostname()
}

pub fn remote_sb_command(args: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    let quoted = args
        .into_iter()
        .map(|arg| shell_quote(arg.as_ref()))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "{REMOTE_PATH_INIT}; \
         if command -v sb >/dev/null 2>&1; then exec sb {quoted}; \
         elif command -v mise >/dev/null 2>&1; then exec mise exec -- sb {quoted}; \
         else echo 'sb not found' >&2; exit 127; fi"
    )
}

fn sh_stdin_command(args: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    let quoted = args
        .into_iter()
        .map(|arg| shell_quote(arg.as_ref()))
        .collect::<Vec<_>>()
        .join(" ");
    if quoted.is_empty() {
        format!("{REMOTE_PATH_INIT}; sh -s")
    } else {
        format!("{REMOTE_PATH_INIT}; sh -s -- {quoted}")
    }
}

fn ssh_command(node: &str, command_line: &str, ssh_options: &[&str]) -> Command {
    let mut command = Command::new("ssh");
    command.arg("-o").arg("BatchMode=yes");
    command.args(ssh_options);
    command.arg(node).arg(command_line);
    command
}

fn spawn_stdin_writer(child: &mut std::process::Child, input: Option<&str>) {
    if let Some(input) = input
        && let Some(mut stdin) = child.stdin.take()
    {
        let data = input.as_bytes().to_vec();
        thread::spawn(move || {
            let _ = stdin.write_all(&data);
        });
    }
}

fn run_ssh(
    node: &str,
    command_line: &str,
    input_text: Option<&str>,
    ssh_options: &[&str],
) -> Result<Output> {
    let mut command = ssh_command(node, command_line, ssh_options);
    command.stdin(if input_text.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| {
        crate::error::SbError::msg(format!("无法执行 ssh 连接节点 {node}: {error}"))
    })?;
    spawn_stdin_writer(&mut child, input_text);
    child.wait_with_output().map_err(|error| {
        crate::error::SbError::msg(format!("无法执行 ssh 连接节点 {node}: {error}"))
    })
}

fn stream_ssh(
    node: &str,
    command_line: &str,
    input_text: Option<&str>,
    ssh_options: &[&str],
) -> Result<i32> {
    let stderr_dup = io::stderr().as_fd().try_clone_to_owned()?;
    let mut command = ssh_command(node, command_line, ssh_options);
    command.stdin(if input_text.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    command.stdout(Stdio::from(stderr_dup));
    command.stderr(Stdio::inherit());
    let mut child = command.spawn().map_err(|error| {
        crate::error::SbError::msg(format!("无法执行 ssh 连接节点 {node}: {error}"))
    })?;
    spawn_stdin_writer(&mut child, input_text);
    let status = child.wait().map_err(|error| {
        crate::error::SbError::msg(format!("无法执行 ssh 连接节点 {node}: {error}"))
    })?;
    let rc = exit_code(&status);
    Ok(if rc < 0 { 128 - rc } else { rc })
}

pub fn run_remote_sh(
    node: &str,
    script: &str,
    args: impl IntoIterator<Item = impl AsRef<str>>,
    ssh_options: &[&str],
) -> Result<Output> {
    run_ssh(node, &sh_stdin_command(args), Some(script), ssh_options)
}

pub fn stream_remote_sh(
    node: &str,
    script: &str,
    args: impl IntoIterator<Item = impl AsRef<str>>,
    ssh_options: &[&str],
) -> Result<i32> {
    stream_ssh(node, &sh_stdin_command(args), Some(script), ssh_options)
}

pub fn run_remote_sb(
    node: &str,
    sb_args: impl IntoIterator<Item = impl AsRef<str>>,
    input_text: Option<&str>,
    ssh_options: &[&str],
) -> Result<Output> {
    run_ssh(node, &remote_sb_command(sb_args), input_text, ssh_options)
}

pub fn stream_remote_sb(
    node: &str,
    sb_args: impl IntoIterator<Item = impl AsRef<str>>,
    ssh_options: &[&str],
) -> Result<i32> {
    stream_ssh(node, &remote_sb_command(sb_args), None, ssh_options)
}

pub fn fetch_remote_json<T: DeserializeOwned>(
    node: &str,
    sb_args: impl IntoIterator<Item = impl AsRef<str>>,
    input_text: Option<&str>,
    ssh_options: &[&str],
) -> Result<T> {
    let output = run_remote_sb(node, sb_args, input_text, ssh_options)?;
    if !output.status.success() {
        bail!("节点 {node} 执行失败: {}", output_detail(&output));
    }
    match serde_json::from_slice(&output.stdout) {
        Ok(value) => Ok(value),
        Err(error) => bail!("节点 {node} 返回了无效 JSON: {error}"),
    }
}

pub fn format_table(headers: &[&str], rows: &[Vec<String>]) -> String {
    let mut widths: Vec<usize> = headers
        .iter()
        .map(|header| header.chars().count())
        .collect();
    for row in rows {
        for (index, cell) in row.iter().enumerate() {
            widths[index] = widths[index].max(cell.chars().count());
        }
    }
    let render = |cells: &[String]| {
        cells
            .iter()
            .enumerate()
            .map(|(index, cell)| {
                let padding = widths[index].saturating_sub(cell.chars().count());
                format!("{cell}{}", " ".repeat(padding))
            })
            .collect::<Vec<_>>()
            .join("  ")
            .trim_end()
            .to_string()
    };
    let headers: Vec<String> = headers.iter().map(|header| header.to_string()).collect();
    let mut lines = vec![render(&headers)];
    for row in rows {
        lines.push(render(row));
    }
    lines.join("\n")
}
