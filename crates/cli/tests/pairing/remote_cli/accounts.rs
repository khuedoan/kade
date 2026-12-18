//! Drive the directory, two publishers, and independent workspaces through the CLI.

use super::{call, cli, host, parse, private_runtime, publish};
use anyhow::{Context as _, Result};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use std::{fs, str};
use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio::process::Child;
use tokio::time;

const DIRECTORY_DENIAL: &str = "Account access denied by the directory";

fn replace(path: &Path, contents: &str) -> Result<()> {
    let next = path.with_extension("next");
    fs::write(&next, contents)?;
    fs::rename(next, path)?;
    Ok(())
}

async fn directory(root: &Path, policy: &Path) -> Result<(Child, String)> {
    let mut child = cli(
        root,
        &[
            "login-server",
            "--accounts",
            policy.to_str().context("policy path")?,
        ],
    )
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()?;
    let mut lines = BufReader::new(child.stdout.take().context("directory stdout")?).lines();
    let Some(ticket) = lines.next_line().await? else {
        let failure = child.wait_with_output().await?;
        anyhow::bail!(
            "Directory failed to start: {}",
            str::from_utf8(&failure.stderr)?
        );
    };
    Ok((child, ticket))
}

fn row(name: &str, address: &str, devices: &[&str]) -> Value {
    json!({"name": name, "address": address, "devices": devices})
}

fn set_policy(path: &Path, rows: &[Value]) -> Result<()> {
    replace(path, &json!({"accounts": rows}).to_string())
}

async fn deny(root: &Path, selector: &str, reason: &str) -> Result<()> {
    let result = cli(root, &["--server", selector, "list"]).output().await?;
    assert!(!result.status.success(), "{result:?}");
    let error = str::from_utf8(&result.stderr)?;
    assert!(error.contains(reason), "{error}");
    Ok(())
}

#[tokio::test]
async fn account_login_routes_and_revokes_at_the_correct_boundary() -> Result<()> {
    time::timeout(Duration::from_secs(90), async {
        let root = private_runtime()?;
        let operator = root.path().join("dir");
        let alice = root.path().join("alice");
        let bob = root.path().join("bob");
        let left = root.path().join("left");
        let right = root.path().join("right");
        for path in [&operator, &alice, &bob, &left, &right] {
            kade_paths::private_directory(path)?;
        }

        let _alice_host = host(&alice).await?;
        let _bob_host = host(&bob).await?;
        let left_id = call(&left, &["peer", "id"]).await?;
        let right_id = call(&right, &["peer", "id"]).await?;
        let (mut alice_publisher, alice_route) = publish(&alice, &left_id).await?;
        let (_bob_publisher, bob_route) = publish(&bob, &right_id).await?;

        let policy = operator.join("accounts.json");
        let alice_entry = row("alice", &alice_route, &[&left_id]);
        let bob_entry = row("bob", &bob_route, &[&right_id]);
        set_policy(
            &policy,
            &[alice_entry.clone(), row("alice", &bob_route, &[&right_id])],
        )?;
        deny_invalid_start(&operator, &policy).await?;

        set_policy(&policy, &[alice_entry.clone(), bob_entry.clone()])?;
        let (_directory, ticket) = directory(&operator, &policy).await?;
        let alice_target = format!("account:alice@{ticket}");
        let bob_target = format!("account:bob@{ticket}");
        let bob_catalog =
            check_selection(&left, &right, &alice_target, &bob_target, &ticket).await?;
        deny(
            &left,
            &format!("account:alice@{alice_route}"),
            "Cannot connect to the account directory",
        )
        .await?;

        set_policy(
            &policy,
            &[
                alice_entry.clone(),
                row("bob", &bob_route, &[&left_id, &right_id]),
            ],
        )?;
        deny(&left, &bob_target, "device not allowed").await?;
        deny(&left, &bob_route, "device not allowed").await?;

        let mut watch = cli(&left, &["-S", &alice_target, "api", "watch"])
            .stdout(Stdio::piped())
            .spawn()?;
        let mut lines = BufReader::new(watch.stdout.take().context("watch stdout")?).lines();
        let first = parse(&lines.next_line().await?.context("first Alice snapshot")?)?;
        assert_eq!(first["host_name"], "alice");
        assert_eq!(first["sessions"][0]["name"], "Alice Work");
        assert_ne!(first["epoch"], bob_catalog["epoch"]);

        replace(&policy, r#"{"accounts":[{"name":"alice"}]}"#)?;
        deny(&left, &alice_target, DIRECTORY_DENIAL).await?;
        deny(&right, &bob_target, DIRECTORY_DENIAL).await?;
        set_policy(
            &policy,
            &[row("alice", &alice_route, &[]), bob_entry.clone()],
        )?;
        deny(&left, &alice_target, DIRECTORY_DENIAL).await?;
        call(&alice, &["session", "new", "After directory revocation"]).await?;
        let update = parse(&lines.next_line().await?.context("updated Alice snapshot")?)?;
        assert!(
            update["sessions"]
                .as_array()
                .context("sessions")?
                .iter()
                .any(|session| session["name"] == "After directory revocation")
        );
        watch.kill().await?;

        alice_publisher.kill().await?;
        let (mut revoked_publisher, revoked_route) = publish(&alice, &right_id).await?;
        set_policy(
            &policy,
            &[row("alice", &revoked_route, &[&left_id]), bob_entry.clone()],
        )?;
        deny(&left, &alice_target, "device not allowed").await?;
        revoked_publisher.kill().await?;

        let (_restored_publisher, new_route) = publish(&alice, &left_id).await?;
        set_policy(&policy, &[row("alice", &new_route, &[&left_id]), bob_entry])?;
        let reconnected = parse(&call(&left, &["-S", &alice_target, "api", "catalog"]).await?)?;
        assert_eq!(reconnected["epoch"], first["epoch"]);
        assert_eq!(reconnected["sessions"], update["sessions"]);
        Ok(())
    })
    .await?
}

async fn deny_invalid_start(operator: &Path, policy: &Path) -> Result<()> {
    let bad = cli(
        operator,
        &[
            "login-server",
            "--accounts",
            policy.to_str().context("policy path")?,
        ],
    )
    .output()
    .await?;
    assert!(!bad.status.success(), "{bad:?}");
    assert!(bad.stdout.is_empty(), "{bad:?}");
    assert!(str::from_utf8(&bad.stderr)?.contains("Duplicate account name"));
    Ok(())
}

async fn check_selection(
    left: &Path,
    right: &Path,
    alice_target: &str,
    bob_target: &str,
    ticket: &str,
) -> Result<Value> {
    call(left, &["-S", alice_target, "session", "new", "Alice Work"]).await?;
    call(right, &["-S", bob_target, "session", "new", "Bob Work"]).await?;

    let catalog = super::super::output(
        cli(right, &["api", "catalog"])
            .env("KADE_SERVER", bob_target)
            .output()
            .await?,
    )?;
    let bob_catalog = parse(&catalog)?;
    assert_eq!(bob_catalog["host_name"], "bob");
    assert_eq!(bob_catalog["sessions"][0]["name"], "Bob Work");
    deny(left, bob_target, DIRECTORY_DENIAL).await?;
    deny(left, &format!("account:missing@{ticket}"), DIRECTORY_DENIAL).await?;
    Ok(bob_catalog)
}
