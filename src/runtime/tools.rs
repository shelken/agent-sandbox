use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::bail;
use crate::error::Result;
use crate::util::{find_in_path, is_executable};

pub(crate) fn mise_data(home: &Path) -> PathBuf {
    env::var_os("MISE_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share/mise"))
}

pub(crate) fn find(name: &str) -> Option<PathBuf> {
    let Some(nix) = env::var_os("SB_NODE_NIX_PATH") else {
        return find_in_path(name);
    };
    let lookup = |dir: PathBuf| dir.join(name);
    if let Some(exe) = env::split_paths(&nix)
        .map(lookup)
        .find(|p| is_executable(p))
    {
        return Some(exe);
    }
    if let Ok(out) = Command::new("mise").args(["which", name]).output()
        && out.status.success()
    {
        let exe = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
        if is_executable(&exe) {
            return Some(exe);
        }
    }
    let home = PathBuf::from(env::var_os("HOME")?);
    let shims = env::var_os("MISE_SHIMS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| mise_data(&home).join("shims"));
    let managed = home.join(".local/share/sb/bin");
    env::split_paths(&env::var_os("PATH")?)
        .filter(|dir| !dir.as_os_str().is_empty() && dir != &shims && dir != &managed)
        .chain([managed.clone()])
        .map(lookup)
        .find(|exe| is_executable(exe))
}

pub(crate) fn check(name: &str, exe: &Path) -> Result<()> {
    let args: &[&str] = match name {
        "msb" => &["inspect", "--help"],
        "gh" => &["pr", "create", "--help"],
        "sb" => &["_node", "probe", "--help"],
        _ => &["--version"],
    };
    if !Command::new(exe).args(args).output()?.status.success() {
        bail!("{name} 不支持 {}，请通过原安装方式升级", args.join(" "));
    }
    Ok(())
}
