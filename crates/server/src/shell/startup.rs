//! Launch the approved command once from the user's interactive shell.
//! Static scripts have no user data. All parameters are literal arguments.

use portable_pty::CommandBuilder;
use std::cell::OnceCell;
use std::fs::{self, Permissions};
use std::path::Path;
use std::{io, iter};
use tempfile::{Builder, TempDir};

#[derive(Default)]
pub(crate) struct Startup(OnceCell<io::Result<TempDir>>);

impl Startup {
    fn files(&self) -> Option<&Path> {
        use std::os::unix::fs::PermissionsExt as _;

        let directory = self.0.get_or_init(|| {
            let directory = Builder::new()
                .prefix("kade-init-")
                .permissions(Permissions::from_mode(0o700))
                .tempdir_in("/tmp")?;

            fs::write(directory.path().join(".zshenv"), include_bytes!("zshenv"))?;
            fs::write(directory.path().join("init.sh"), include_bytes!("init.sh"))?;
            Ok(directory)
        });

        directory.as_ref().ok().map(TempDir::path)
    }

    pub(crate) fn resume(&self, agent: &CommandBuilder) -> Option<CommandBuilder> {
        let directory = agent.get_cwd()?;
        let interactive = super::interactive(Some(Path::new(directory)));
        let executable = interactive.get_shell();
        let name = Path::new(&executable).file_name()?.to_str()?;
        let login = interactive.is_default_prog();
        let mut shell = if name == "zsh" || !login {
            interactive
        } else {
            let mut command = CommandBuilder::new(&executable);
            command.cwd(directory);
            command.env("SHELL", &executable);
            command
        };

        let words: Vec<_> = iter::once(directory)
            .chain(agent.get_argv())
            .map(|arg| arg.to_str().filter(|word| !word.contains(['\r', '\n'])))
            .collect::<Option<_>>()?;
        shell.env("KADE_AGENT", words.join("\n"));

        match name {
            "fish" => {
                if login {
                    shell.arg("--login");
                }
                shell.args(["-i", "-C", include_str!("init.fish")]);
            }
            "nu" => shell.args(["-e", include_str!("init.nu")]),
            "bash" | "yash" => {
                shell.arg("--rcfile");
                shell.arg(self.files()?.join("init.sh"));
                shell.arg("-i");
            }
            "zsh" => override_path(&mut shell, "ZDOTDIR", self.files()?),
            "sh" | "ash" | "dash" | "ksh" | "mksh" | "oksh" | "pdksh" => {
                override_path(&mut shell, "ENV", &self.files()?.join("init.sh"));
            }
            _ => return None,
        }

        Some(shell)
    }
}

fn override_path(shell: &mut CommandBuilder, key: &str, path: &Path) {
    let saved = format!("KADE_SAVED_{key}");
    if let Some(original) = shell.get_env(key).map(ToOwned::to_owned) {
        shell.env(saved, original);
    } else {
        shell.env_remove(saved);
    }

    shell.env(key, path);
    if !shell.is_default_prog() {
        shell.arg("-i");
    }
}
