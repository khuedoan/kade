use super::{edit, inputs, observe, observe_files};
use anyhow::Result;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;
use std::{fs, io};

fn expect_change(file: &Path, edit: impl FnOnce() -> io::Result<()>) -> Result<()> {
    let (tx, rx) = mpsc::channel();
    let _watch = observe(file, move || {
        tx.send(()).expect("active watcher");
    })?;
    edit()?;
    rx.recv_timeout(Duration::from_secs(4))?;
    Ok(())
}

#[test]
fn watches_atomic_desktop_saves_and_lua_edits_together() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let lua = dir.path().join("config.lua");
    let settings = dir.path().join(edit::FILE);
    let paths = [lua.clone(), settings.clone()];
    let temp = dir.path().join("out.json");
    fs::write(&temp, "{}")?;
    let expect = |edit: &dyn Fn() -> io::Result<()>| -> Result<()> {
        let (tx, rx) = mpsc::channel();
        let _watch = observe_files(&paths, move || {
            tx.send(()).expect("active watcher");
        })?;
        edit()?;
        rx.recv_timeout(Duration::from_secs(4))?;
        Ok(())
    };
    expect(&|| fs::rename(&temp, &settings))?;
    expect(&|| fs::write(&lua, "return {}"))?;
    Ok(())
}

#[test]
fn watches_creation_replacement_and_removal_of_the_file_and_directory() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path().join("xdg/kade");
    let file = dir.join("config.lua");
    expect_change(&file, || fs::create_dir_all(&dir))?;
    expect_change(&file, || fs::write(&file, "return {}"))?;
    let temp = dir.join("save.lua");
    fs::write(&temp, "return { terminal = {} }")?;
    expect_change(&file, || fs::rename(&temp, &file))?;
    expect_change(&file, || fs::remove_file(&file))?;
    expect_change(&file, || fs::remove_dir(&dir))?;
    expect_change(&file, || fs::create_dir(&dir))?;
    Ok(())
}

#[test]
fn follows_relative_links_and_new_targets_after_an_atomic_swap() -> Result<()> {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir()?;
    let root = root.path().canonicalize()?;
    let config = root.join("kade");
    let file = config.join("config.lua");
    let dotfiles = root.join("dotfiles");
    fs::create_dir(&dotfiles)?;
    fs::create_dir(&config)?;
    symlink("../dotfiles/one.lua", &file)?;
    let first = dotfiles.join("one.lua");
    expect_change(&file, || fs::write(&first, "return {}"))?;
    let swap = config.join("swap");
    symlink("../dotfiles/two.lua", &swap)?;
    expect_change(&file, || fs::rename(&swap, &file))?;
    assert!(!inputs(&file).contains(&first));

    let second = dotfiles.join("two.lua");
    expect_change(&file, || fs::write(&second, "return {}"))?;
    expect_change(&file, || fs::write(&second, "return { shortcuts = {} }"))?;
    expect_change(&file, || fs::remove_file(&second))?;
    symlink("../kade/config.lua", &second)?;
    assert!(inputs(&file).contains(&second));
    expect_change(&file, || fs::remove_file(&second))?;
    Ok(())
}

#[test]
fn follows_a_replaced_directory_link() -> Result<()> {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir()?;
    let dir = root.path().join("kade");
    let file = dir.join("config.lua");
    let first = root.path().join("one");
    let second = root.path().join("two");
    fs::create_dir(&first)?;
    fs::create_dir(&second)?;
    symlink(&first, &dir)?;
    let swap = root.path().join("swap");
    symlink(&second, &swap)?;
    expect_change(&file, || fs::rename(&swap, &dir))?;
    expect_change(&file, || fs::write(second.join("config.lua"), "return {}"))?;
    Ok(())
}
