use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use clap::Args;
use serde::Deserialize;

use crate::bail;
use crate::error::{Result, SbError};
use crate::runtime::tools;
use crate::util::{find_in_path, output_detail, random_hex, sha256_hex};

const MANIFEST: &str = include_str!("../../bootstrap.toml");

#[derive(Args)]
pub struct Options {
    #[arg(long)]
    pins: String,
    #[arg(long)]
    archive: Option<PathBuf>,
    #[arg(long)]
    msb: bool,
    #[arg(long)]
    gh: bool,
}

pub(super) fn pins_digest() -> String {
    sha256_hex(MANIFEST.as_bytes())
}

#[derive(Deserialize)]
pub(super) struct Platform {
    pub(super) mise: Asset,
    pub(super) msb: Asset,
    pub(super) gh: Asset,
}

#[derive(Deserialize)]
pub(super) struct Asset {
    repo: String,
    pub(super) tag: String,
    asset: String,
    sha256: String,
}

impl Asset {
    fn url(&self) -> String {
        let name = self
            .asset
            .replace("{version}", self.tag.trim_start_matches('v'));
        format!(
            "https://github.com/{}/releases/download/{}/{name}",
            self.repo, self.tag
        )
    }
}

pub(super) fn platform_pins(platform: &str) -> Result<Platform> {
    let mut pins: BTreeMap<String, Platform> =
        toml::from_str(MANIFEST).map_err(|err| SbError::msg(format!("工具清单解析失败: {err}")))?;
    pins.remove(platform)
        .ok_or_else(|| SbError::msg(format!("没有适用于 {platform} 的工具清单")))
}

pub(super) fn download(url: &str) -> Result<Vec<u8>> {
    let out = Command::new("curl")
        .args([
            "-qfsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "10",
            url,
        ])
        .output()?;
    if !out.status.success() {
        bail!("下载 {url} 失败: {}", output_detail(&out));
    }
    Ok(out.stdout)
}

fn checked(command: &mut Command) -> Result<String> {
    let out = command.output()?;
    if !out.status.success() {
        bail!(
            "{} 执行失败: {}",
            command.get_program().to_string_lossy(),
            output_detail(&out)
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

struct Installer {
    bin: PathBuf,
    work: PathBuf,
    installs: PathBuf,
}

impl Drop for Installer {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.work);
    }
}

impl Installer {
    fn new(home: &Path) -> Result<Self> {
        let bin = home.join(".local/share/sb/bin");
        let work = bin.join(format!(".bootstrap-{}", random_hex(8)));
        fs::create_dir_all(&bin)?;
        fs::DirBuilder::new().mode(0o700).create(&work)?;
        Ok(Self {
            bin,
            work,
            installs: tools::mise_data(home).join("installs"),
        })
    }

    fn fetch(&self, asset: &Asset) -> Result<PathBuf> {
        let url = asset.url();
        let bytes = download(&url)?;
        if sha256_hex(&bytes) != asset.sha256 {
            bail!("{url} SHA-256 校验失败");
        }
        let file = self.work.join(url.rsplit('/').next().unwrap());
        fs::write(&file, bytes)?;
        Ok(file)
    }

    fn mise(&self, asset: &Asset) -> Result<PathBuf> {
        if let Some(mise) = find_in_path("mise") {
            return Ok(mise);
        }
        self.check_destination("mise")?;
        let file = self.fetch(asset)?;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755))?;
        tools::check("mise", &file)?;
        let dest = self.bin.join("mise");
        fs::hard_link(file, &dest)?;
        Ok(dest)
    }

    fn install(
        &self,
        mise: &Path,
        name: &str,
        version: &str,
        archive: &Path,
        digest: &str,
    ) -> Result<()> {
        let dest = self.bin.join(name);
        let spec = format!(
            "http:sb-node-{name}-{digest}[url=file://{},checksum=sha256:{digest}]@{version}",
            archive.display()
        );
        let run = |action: &str| {
            checked(
                Command::new(mise)
                    .env("MISE_SHIMS_DIR", self.bin.with_file_name("shims"))
                    .env("MISE_NO_CONFIG", "1")
                    .env("MISE_AUTO_INSTALL", "false")
                    .env("MISE_LOCKFILE", "false")
                    .args([action, &spec]),
            )
        };
        run("install")?;
        let root = PathBuf::from(run("where")?);
        let exe = root.join(if name == "gh" { "bin/gh" } else { name });
        tools::check(name, &exe)?;
        if dest.is_symlink() {
            if dest.read_link()? == exe {
                return Ok(());
            }
            self.check_destination(name)?;
            let link = self.work.join(name);
            symlink(exe, &link)?;
            fs::rename(link, dest)?;
        } else {
            symlink(exe, dest)?;
        }
        Ok(())
    }

    fn check_destination(&self, name: &str) -> Result<()> {
        let dest = self.bin.join(name);
        if dest.exists() {
            bail!("{} 已存在但不可用，请检查后重试", dest.display());
        }
        if !dest.is_symlink() {
            return Ok(());
        }
        let target = dest.read_link()?;
        let owned = target.strip_prefix(&self.installs).is_ok_and(|relative| {
            relative
                .to_string_lossy()
                .starts_with(&format!("http-sb-node-{name}-"))
                && relative.ends_with(name)
        });
        if !owned {
            bail!("保留非托管链接 {}", dest.display());
        }
        Ok(())
    }
}

pub(super) fn run(home: &str, options: Options) -> Result<()> {
    if options.pins != pins_digest() {
        bail!("远端工具清单与控制端不一致，请升级 sb");
    }
    let pins = platform_pins(&super::probe::platform())?;
    let installer = Installer::new(Path::new(home))?;
    let mut missing = Vec::new();
    for (name, needed, asset) in [("msb", options.msb, pins.msb), ("gh", options.gh, pins.gh)] {
        if !needed {
            continue;
        }
        if let Some(exe) = tools::find(name) {
            tools::check(name, &exe)?;
        } else {
            installer.check_destination(name)?;
            missing.push((name, asset));
        }
    }
    let archive = options.archive.filter(|_| tools::find("sb").is_none());
    if archive.is_some() {
        installer.check_destination("sb")?;
    } else if missing.is_empty() {
        return Ok(());
    }
    let mise = installer.mise(&pins.mise)?;
    if let Some(archive) = archive {
        let digest = sha256_hex(&fs::read(&archive)?);
        installer.install(&mise, "sb", env!("CARGO_PKG_VERSION"), &archive, &digest)?;
    }
    for (name, asset) in missing {
        let file = installer.fetch(&asset)?;
        installer.install(
            &mise,
            name,
            asset.tag.trim_start_matches('v'),
            &file,
            &asset.sha256,
        )?;
    }
    Ok(())
}
