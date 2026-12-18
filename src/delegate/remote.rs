use std::ffi::CStr;
use std::io::Write;
use std::process::{Command, Output, Stdio};
use std::thread;

use serde::de::DeserializeOwned;

use crate::bail;
use crate::error::{Result, SbError};
use crate::util::{output_detail, shell_quote};

pub(super) const REMOTE_PATH_EXPORT: &str = r#"export MISE_AUTO_INSTALL=false
export PATH="$HOME/.nix-profile/bin:/etc/profiles/per-user/${USER:-$(id -un)}/bin:/run/current-system/sw/bin:/nix/var/nix/profiles/default/bin:$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH:$HOME/.local/share/sb/bin:$HOME/.local/share/mise/shims"
if command -v mise >/dev/null 2>&1; then
    for name in sb msb gh; do
        command -v "$name" >/dev/null 2>&1 && continue
        exe=$(mise which "$name" </dev/null 2>/dev/null) || continue
        [ -x "$exe" ] && PATH="$PATH:${exe%/*}"
    done
fi"#;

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
    let script = format!("{REMOTE_PATH_EXPORT}; exec sb {quoted}");
    format!("sh -c {}", shell_quote(&script))
}

pub fn run_remote_sb(
    node: &str,
    sb_args: impl IntoIterator<Item = impl AsRef<str>>,
    input_text: Option<&str>,
    ssh_options: &[&str],
) -> Result<Output> {
    run_ssh(
        node,
        &remote_sb_command(sb_args),
        input_text.map(str::as_bytes),
        ssh_options,
    )
}

pub(super) fn run_ssh(
    node: &str,
    script: &str,
    input: Option<&[u8]>,
    ssh_options: &[&str],
) -> Result<Output> {
    let mut command = Command::new("ssh");
    command.arg("-o").arg("BatchMode=yes");
    command.args(ssh_options);
    command.arg("--").arg(node).arg(script);
    command.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => bail!("无法执行 ssh 连接节点 {node}: {error}"),
    };
    if let Some(input) = input
        && let Some(mut stdin) = child.stdin.take()
    {
        return thread::scope(|scope| {
            let writer = scope.spawn(move || stdin.write_all(input));
            let output = child.wait_with_output()?;
            let written = writer
                .join()
                .map_err(|_| SbError::msg("SSH 输入传输中断"))?;
            if output.status.success() {
                written?;
            }
            Ok(output)
        });
    }
    Ok(child.wait_with_output()?)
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
