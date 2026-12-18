use crate::terminfo;
use portable_pty::CommandBuilder;
#[cfg(any(test, target_os = "macos"))]
use std::ffi::OsStr;
use std::io;
use std::path::Path;

pub(crate) fn terminal_environment(command: &mut CommandBuilder, name: &str) {
    command.env("TERM", terminfo::term());
    command.env("COLORTERM", "truecolor");
    command.env("TERM_PROGRAM", "Kade");
    command.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
    command.env("KADE_TERMINAL", name);

    // A Finder launch can omit the locale. In that case Zsh edits UTF-8 as bytes.
    #[cfg(target_os = "macos")]
    if ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .all(|key| command.get_env(key).is_none_or(OsStr::is_empty))
    {
        if Path::new("/usr/share/locale/C.UTF-8/LC_CTYPE").is_file() {
            command.env("LANG", "C.UTF-8");
        } else {
            command.env("LC_CTYPE", "UTF-8");
        }
    }
}

pub(crate) fn default_shell() -> CommandBuilder {
    let mut command = CommandBuilder::new_default_prog();
    if command.get_env("IN_NIX_SHELL").is_some()
        && command
            .get_env("SHELL")
            .is_some_and(|shell| nix_bash(Path::new(shell)))
    {
        command.env_remove("SHELL");
    }

    command
}

pub(crate) fn interactive(cwd: Option<&Path>) -> CommandBuilder {
    let login_shell = default_shell();
    let executable = login_shell.get_shell();
    let mut shell = if cfg!(target_os = "macos") {
        login_shell
    } else {
        CommandBuilder::new(&executable)
    };
    shell.env("SHELL", executable);

    if let Some(dir) = cwd {
        shell.cwd(dir);
    }
    shell
}

pub(crate) fn check_directory(path: &Path) -> io::Result<()> {
    if !path.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }

    // Resolving "." requires search access on the directory itself.
    path.join(".").metadata().map(drop)
}

fn nix_bash(shell: &Path) -> bool {
    let Some(package) = shell.parent().and_then(Path::parent) else {
        return false;
    };

    shell.ends_with("bin/bash")
        && package.parent() == Some(Path::new("/nix/store"))
        && package
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.split_once('-'))
            .is_some_and(|(_, package)| package.starts_with("bash-"))
}
