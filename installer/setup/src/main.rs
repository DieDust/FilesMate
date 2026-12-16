#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[cfg(windows)]
mod file_lock;
#[cfg(windows)]
mod installation;
#[cfg(windows)]
mod legacy_cache;
#[cfg(windows)]
mod ownership;
#[cfg(windows)]
mod package;
#[cfg(windows)]
mod platform;
#[cfg(windows)]
mod process;
#[cfg(windows)]
mod uninstall;
#[cfg(windows)]
mod update;
#[cfg(windows)]
#[path = "../../windows_version.rs"]
mod windows_version;

#[cfg(windows)]
fn main() {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let code = match run(&args) {
        Ok(code) => code,
        Err(error) => {
            let message = format!("{error:#}");
            let status = if let Some(busy) = error.downcast_ref::<process::BackgroundBusy>() {
                platform::write_fields(&[("message", &message), ("busy_pid", &busy.0.to_string())])
            } else {
                platform::write_status(&message)
            };
            if status.is_err() {
                platform::show_error(&message);
            }
            1
        }
    };
    std::process::exit(code as i32);
}

#[cfg(windows)]
fn run(args: &[std::ffi::OsString]) -> anyhow::Result<u32> {
    use anyhow::Context;
    use std::path::Path;

    let env = platform::Environment::load()?;
    if let [mode, target, product] = args
        && mode == "uninstall"
    {
        let channel = ownership::Channel::read(product.to_str().unwrap_or_default())?;
        uninstall::run(&env, channel, Path::new(target))?;
        return Ok(0);
    }
    let current = std::env::current_exe()?;
    let package = package::Package::load(
        current
            .parent()
            .context("The setup worker has no directory")?
            .to_owned(),
    )?;
    let setup = installation::Setup {
        env: &env,
        package: &package,
    };

    match args {
        [mode] if mode == "discover" => {
            let choices = setup.discover()?;
            let recommended = setup.recommended();
            let best = match choices.as_slice() {
                [only] => only.install.target.to_string_lossy().into_owned(),
                [] if setup.inspect(&recommended).is_ok() => {
                    recommended.to_string_lossy().into_owned()
                }
                _ => String::new(),
            };
            let registered = platform::Registration::new(&env, package.channel).location()?;
            let initial = registered
                .as_ref()
                .map_or(best, |path| path.to_string_lossy().into_owned());
            let options = choices
                .iter()
                .map(|entry| entry.install.target.to_string_lossy())
                .collect::<Vec<_>>()
                .join("  |  ");
            platform::write_fields(&[
                ("path", &initial),
                ("count", &choices.len().to_string()),
                ("choices", &options),
            ])?;
        }
        [mode, path] if mode == "inspect" => {
            let inspected = setup.inspect(Path::new(path))?;
            let target = inspected
                .install
                .target
                .to_str()
                .context("The installation path needs to use Unicode")?;
            let upgrade = if inspected.previous.is_some() {
                "1"
            } else {
                "0"
            };
            platform::write_fields(&[("path", target), ("upgrade", upgrade)])?;
        }
        [mode, path] if mode == "prepare" => {
            let inspected = setup.inspect(Path::new(path))?;
            if let Some(previous) = inspected.previous {
                process::request_exit(&inspected.install.target, &previous)?;
            }
        }
        [mode, path] if mode == "install" => {
            let selected = setup.inspect(Path::new(path))?;
            setup.install(&selected)?;
            if let Some(previous) = &selected.previous
                && previous.owner.version != package.manifest.version
            {
                let _ = installation::update_receipt(
                    &selected.install,
                    &previous.owner.version,
                    &package.manifest.version,
                    "",
                );
            }
        }
        [mode, path] if mode == "launch" => setup.launch(Path::new(path))?,
        [mode, executable, flag, request] if mode == "in-app" && flag == "--filesmate-update" => {
            return update::apply(&setup, Path::new(executable), Path::new(request));
        }
        _ => anyhow::bail!("Unrecognized FilesMate setup command"),
    }
    Ok(0)
}

#[cfg(not(windows))]
fn main() {
    eprintln!("FilesMate setup requires Windows");
    std::process::exit(1);
}
