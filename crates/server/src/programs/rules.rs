use super::process::{self, Process};
use super::target::{Directory, Executable};
use super::{Error, Result};
use crate::platform;
use portable_pty::CommandBuilder;
use rustix::fs::OFlags;
use rustix::process as unix_process;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(crate) struct RestartRules(BTreeMap<PathBuf, ConfiguredRule>);

#[derive(Serialize)]
struct ConfiguredRule {
    program: Executable,
    args: Option<Vec<String>>,
    cwd: Option<Directory>,

    executable: Executable,
    arguments: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    program: PathBuf,
    args: Option<Vec<String>>,
    cwd: Option<PathBuf>,
    resume: Vec<String>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct DetectedProgram {
    program: PathBuf,
    cwd: PathBuf,
    fingerprint: [u8; 32],
}

impl ConfiguredRule {
    fn fingerprint(&self, cwd: &Directory) -> Option<[u8; 32]> {
        use sha2::{Digest as _, Sha256};

        let data = serde_json::to_vec(&(self, cwd)).ok()?;
        Some(Sha256::digest(data).into())
    }
}

impl RestartRules {
    pub(crate) fn load() -> Result<Self> {
        use std::io::Read as _;
        use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};

        const LIMIT: u64 = 65_536;

        let path = kade_paths::config()?.join("resume-rules.json");
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(OFlags::NOFOLLOW.bits().cast_signed())
            .open(&path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(Error::RulesFile(path, error)),
        };

        let meta = file.metadata()?;
        if !meta.is_file()
            || meta.uid() != unix_process::getuid().as_raw()
            || meta.mode() & 0o022 != 0
        {
            return Err(Error::RulesOwner);
        }

        let mut bytes = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > LIMIT {
            return Err(Error::RulesLimit);
        }

        Self::configure(serde_json::from_slice(&bytes)?)
    }

    fn configure(rules: Vec<Rule>) -> Result<Self> {
        let mut configured = BTreeMap::new();

        for rule in rules {
            let program = Executable::read(&rule.program)?;
            let (resume, arguments) = rule.resume.split_first().ok_or(Error::ResumeCommand)?;
            let executable = Executable::read(Path::new(resume))?;
            if arguments
                .iter()
                .chain(rule.args.iter().flatten())
                .any(|arg| arg.contains('\0'))
            {
                return Err(Error::Argument);
            }

            let inserted = configured.insert(
                rule.program,
                ConfiguredRule {
                    program,
                    args: rule.args,
                    cwd: rule.cwd.as_deref().map(Directory::read).transpose()?,
                    executable,
                    arguments: arguments.to_vec(),
                },
            );
            if inserted.is_some() {
                return Err(Error::DuplicateRule);
            }
        }

        Ok(Self(configured))
    }

    pub(crate) fn detect(&self, shell: u32) -> Option<DetectedProgram> {
        if self.0.is_empty() {
            return None;
        }

        let pid = Process::read(shell)?.foreground?;
        let stamp = process::stamp(pid, shell)?;
        let image = platform::executable(pid)?;
        let command = Process::read(pid)?.arguments()?;
        let current = || Directory::read(&platform::directory(pid)?).ok();
        let cwd = current()?;

        let detected = self.match_program(&image, &command, &cwd)?;
        (Process::read(shell)?.foreground == Some(pid)
            && process::stamp(pid, shell) == Some(stamp)
            && self
                .0
                .get(&detected.program)?
                .program
                .matches(&platform::executable(pid)?)
            && current()? == cwd)
            .then_some(detected)
    }

    fn match_program(
        &self,
        image: &Path,
        command: &[u8],
        cwd: &Directory,
    ) -> Option<DetectedProgram> {
        use std::os::unix::ffi::OsStrExt as _;

        let mut argv = command.strip_suffix(&[0])?.split(|&byte| byte == 0);
        let invocation = Path::new(OsStr::from_bytes(argv.next()?)).file_name()?;
        let (program, rule) = self.0.iter().find(|(program, rule)| {
            rule.program.image == image
                && program.file_name() == Some(invocation)
                && rule
                    .args
                    .as_ref()
                    .is_none_or(|args| argv.clone().eq(args.iter().map(String::as_bytes)))
                && rule.cwd.as_ref().is_none_or(|required| required == cwd)
        })?;
        if Executable::read(program).ok()? != rule.program {
            return None;
        }

        Some(DetectedProgram {
            program: program.clone(),
            cwd: cwd.path.clone(),
            fingerprint: rule.fingerprint(cwd)?,
        })
    }

    pub(crate) fn command(&self, saved: &DetectedProgram) -> Option<CommandBuilder> {
        let rule = self.0.get(&saved.program)?;
        let cwd = Directory::read(&saved.cwd).ok()?;
        if saved.fingerprint != rule.fingerprint(&cwd)?
            || Executable::read(&saved.program).ok()? != rule.program
        {
            return None;
        }

        rule.executable.command(&rule.arguments, &cwd).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use std::ffi::OsString;
    use std::fs;

    fn executable(path: &Path) -> Result<()> {
        use std::os::unix::fs::PermissionsExt as _;

        fs::write(path, [])?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        Ok(())
    }

    #[test]
    fn lean_recovery_traces() -> Result<()> {
        let traces = include_str!("../../tests/fixtures/recovery.tsv");
        assert_eq!(traces.lines().count(), 36);

        for trace in traces.lines() {
            let fields: Vec<_> = trace.split('\t').collect();
            let [observation, startup, saved, ran] = fields[..] else {
                panic!("Invalid recovery trace {trace}");
            };

            let root = tempfile::tempdir()?;
            let base = root.path().canonicalize()?;
            let program = base.join("editor");
            let resume = base.join("restore");
            let cwd = base.join("project");
            fs::create_dir(&cwd)?;
            executable(&program)?;
            executable(&resume)?;

            let rule = || Rule {
                program: program.clone(),
                args: Some(vec!["two words".into(), String::new()]),
                cwd: Some(cwd.clone()),
                resume: vec![
                    resume.to_string_lossy().into_owned(),
                    "literal $x".into(),
                    String::new(),
                ],
            };
            let rules = RestartRules::configure(vec![rule()])?;

            let project = Directory::read(&cwd)?;
            let command = b"editor\0two words\0\0";
            let detected = match observation {
                "running" => rules.match_program(&program, command, &project),
                "completed" => rules.detect(u32::MAX),
                "other-image" => rules.match_program(&resume, command, &project),
                "other-directory" => {
                    rules.match_program(&program, command, &Directory::read(root.path())?)
                }
                "missing-argument" => {
                    rules.match_program(&program, b"editor\0two words\0", &project)
                }
                "extra-argument" => {
                    rules.match_program(&program, b"editor\0two words\0\0more\0", &project)
                }
                _ => panic!("Unknown process in {trace}"),
            };
            assert_eq!(detected.is_some(), saved.parse::<bool>()?, "{trace}");

            let mut current = rule();
            match startup {
                "same" => {}
                "changed-args" => current.args = None,
                "changed-resume" => {
                    current.resume =
                        vec![resume.to_string_lossy().into_owned(), "different".into()];
                }
                "replaced-program" | "replaced-executable" => {
                    let path = if startup == "replaced-program" {
                        &program
                    } else {
                        &resume
                    };
                    fs::rename(path, root.path().join("old"))?;
                    executable(path)?;
                }
                "replaced-directory" => {
                    fs::rename(&cwd, root.path().join("old"))?;
                    fs::create_dir(&cwd)?;
                }
                _ => panic!("Unknown startup in {trace}"),
            }

            let rules = RestartRules::configure(vec![current])?;
            let command = detected.as_ref().and_then(|saved| rules.command(saved));
            assert_eq!(command.is_some(), ran.parse::<bool>()?, "{trace}");
            if let Some(command) = command {
                assert_eq!(
                    command.get_argv(),
                    &[
                        resume.into_os_string(),
                        OsString::from("literal $x"),
                        OsString::new()
                    ]
                );
                assert_eq!(command.get_cwd(), Some(&cwd.into_os_string()));
            }
        }

        Ok(())
    }
}
