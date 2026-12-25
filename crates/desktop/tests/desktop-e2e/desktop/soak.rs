//! Exercise the same shell through two delayed Iroh clients and publisher restarts.

use super::Rig;
use crate::fixture::{self, Process};
use crate::mesh::{self, Route};
use crate::ui_trace;
use anyhow::{Context as _, Result, ensure};
use kade_protocol::terminal::PaneController;
use std::fs::{self, File};
use std::io::Read as _;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{env, thread};

const RECOVERY: Duration = Duration::from_secs(45);

struct Job {
    log: File,
    received: usize,
}

impl Job {
    fn start(host: &Rig) -> Result<Self> {
        let script = host.path("job.py");
        fs::write(&script, include_str!("soak.py"))?;

        host.cli(&[
            "send",
            "--submit",
            "main",
            &format!("python3 -u {}", fixture::shell_path(&script)),
        ])?;

        let log = host.path("received");
        let pid = fixture::nonempty(&log, "foreground job starts")?;
        let mut job = Self {
            log: File::open(log)?,
            received: 0,
        };

        job.expect(&super::parse_pid(&pid)?.to_string(), fixture::WAIT)?;

        Ok(job)
    }

    fn expect(&mut self, line: &str, timeout: Duration) -> Result<()> {
        let expected = format!("{line}\n");
        let mut actual = String::new();

        fixture::wait(line, timeout, || {
            self.log.read_to_string(&mut actual)?;
            ensure!(
                expected.starts_with(&actual),
                "After {} records, expected {expected:?}, received {actual:?}",
                self.received
            );

            Ok((actual == expected).then_some(()))
        })
        .with_context(|| {
            format!(
                "Received {actual:?} after {} complete records",
                self.received
            )
        })?;

        self.received += 1;
        Ok(())
    }

    fn send(&mut self, client: &Rig, line: &str) -> Result<()> {
        client.cmd(line)?;

        self.expect(line, fixture::WAIT).with_context(|| {
            format!(
                "Sending {line:?} with focus on {:?}",
                client.display.focused()
            )
        })
    }

    fn handoff(
        &mut self,
        desk: &Rig,
        laptop: &Rig,
        network: &mesh::Network,
        round: usize,
    ) -> Result<(u64, u64)> {
        let first = owner(desk, 1, None).with_context(|| {
            format!(
                "Request from laptop in round {round}, viewers {:?}, focus {:?}",
                desk.viewers(),
                laptop.display.focused()
            )
        })?;

        laptop.cmd("blocked")?;
        self.send(desk, &format!("desk-{round}"))?;

        laptop.palette("Take pane control")?;
        owner(desk, 1, Some(first)).context("Laptop takes control")?;
        desk.cmd("blocked")?;
        self.send(laptop, &format!("burst-{round}"))?;

        laptop.display.keys(&["ctrl+c"])?;
        self.expect("interrupt", fixture::WAIT)?;

        let link = |state| {
            fixture::output(
                network
                    .command(&laptop.display.env, Path::new("ip"))
                    .args(["link", "set", "client1", state]),
            )
        };

        link("down")?;
        thread::sleep(Duration::from_millis(500));
        link("up")?;
        self.after_outage(desk, laptop, round)?;

        let leaving = owner(desk, 1, None).context("Laptop after link recovery")?;
        Ok((first, leaving))
    }

    fn after_outage(&mut self, host: &Rig, client: &Rig, round: usize) -> Result<()> {
        let line = format!("laptop-{round}");
        let drained = || fs::read_to_string(host.path("drained"));
        let ready = || fs::read_to_string(host.path("ready"));
        let before = drained();
        let start = Instant::now();

        // The runner and the job share CLOCK_MONOTONIC across network namespaces.
        let send_ns = ui_trace::monotonic_nanos()?;
        client.cmd(&line)?;
        let submitted_ns = ui_trace::monotonic_nanos()?;
        let timing = || {
            format!(
                "send_ns={send_ns} submitted_ns={submitted_ns}, \
                 last burst at send {before:?}, now {:?}, ready {:?}",
                drained(),
                ready()
            )
        };

        self.expect(&line, RECOVERY).with_context(|| {
            format!(
                "After outage {round}, {}, control {:?}, viewers {:?}, focus {:?}",
                timing(),
                host.control_status(),
                host.viewers(),
                client.display.focused()
            )
        })?;

        let journal_ns = ui_trace::monotonic_nanos()?;
        let elapsed = start.elapsed();
        let observed = ready().context("Reading the PTY input observation")?;
        let readable_ns = observed_input(round, &observed, send_ns..=journal_ns)?;
        let output = drained().context("Reading the PTY output observation")?;
        let write = output
            .strip_prefix(&format!("burst-{round} "))
            .with_context(|| format!("Expected burst-{round}, got {output:?}"))?;

        println!(
            "recovery={round} send_ns={send_ns} submitted_ns={submitted_ns} \
             readable_ns={readable_ns} journal_ns={journal_ns} {write}"
        );

        if elapsed >= fixture::WAIT {
            println!("Delayed {line} after {elapsed:?}, {}", timing());
        }

        Ok(())
    }
}

fn observed_input(round: usize, record: &str, interval: RangeInclusive<u64>) -> Result<u64> {
    let ready: u64 = record
        .strip_prefix(&format!("burst-{round} readable_ns="))
        .with_context(|| format!("Expected input for burst-{round}, got {record:?}"))?
        .parse()?;

    ensure!(
        interval.contains(&ready),
        "Input for burst-{round} at {ready} ns falls outside {interval:?}"
    );
    Ok(ready)
}

fn owner(host: &Rig, waiting: usize, previous: Option<u64>) -> Result<u64> {
    fixture::wait(
        "one explicit controller and the expected queue",
        RECOVERY,
        || {
            let status = host.control_status()?;

            Ok(match status.controller {
                Some(PaneController::Explicit { attachment })
                    if status.waiting.len() == waiting && Some(attachment) != previous =>
                {
                    println!("control={status:?}");
                    Some(attachment)
                }
                _ => None,
            })
        },
    )
    .with_context(|| format!("Last control status {:?}", host.control_status()))
}

fn sample(label: &str, process: &Process) -> Result<()> {
    let path = PathBuf::from(format!("/proc/{}", process.0.id()));
    let status = fs::read_to_string(path.join("status"))?;
    let fields: Vec<_> = status
        .lines()
        .filter(|line| line.starts_with("VmRSS:") || line.starts_with("Threads:"))
        .collect();

    println!(
        "{label} pid={} fds={} {}",
        process.0.id(),
        path.join("fd").read_dir()?.count(),
        fields.join(" ")
    );
    Ok(())
}

fn soak_limits() -> Result<(Duration, usize)> {
    let seconds = env::var("KADE_SOAK_SECONDS")
        .unwrap_or_else(|_| "0".to_owned())
        .parse()?;
    let checks = env::var("KADE_SOAK_CHECKS")
        .unwrap_or_else(|_| "12".to_owned())
        .parse::<usize>()?;

    Ok((Duration::from_secs(seconds), checks))
}

#[test]
fn input_observation_must_match_the_burst_and_time_window() -> Result<()> {
    let check = |record: &str| observed_input(1, record, 10..=20);

    assert_eq!(check("burst-1 readable_ns=10")?, 10);
    assert_eq!(check("burst-1 readable_ns=20")?, 20);
    for record in [
        "burst-11 readable_ns=15",
        "burst-1 readable_ns=9",
        "burst-1 readable_ns=21",
        "burst-1 readable_ns=invalid",
    ] {
        assert!(check(record).is_err(), "{record}");
    }

    Ok(())
}

#[test]
#[ignore = "requires three private network stacks and two Wayland compositors"]
fn iroh_soak() -> Result<()> {
    let (duration, checks) = soak_limits()?;
    let route = Route::direct()?;
    let network = route.second_client()?;
    let mut desk = Rig::with_test_renderer()?;
    let laptop = Rig::with_test_renderer()?;

    let env = &laptop.display.env;
    for (net, name) in [(&route.host, "host1"), (&network, "client1")] {
        fixture::output(net.command(env, Path::new("tc")).args([
            "qdisc", "add", "dev", name, "root", "netem", "delay", "40ms",
        ]))?;
    }

    desk.start_host(Some(&route))?;
    let mut publish = route.publisher(&desk, &[&desk, &laptop])?;
    publish.args(["--direct-only", "--port", "49153"]);
    let (mut publisher, ticket) = mesh::start_address(&mut publish)?;

    let args = ["--iroh", &ticket];
    let (desk_app, _) = desk.open(&args)?;
    let pid = desk.shell_pid("initial shell over Iroh")?;

    let attached = |count| {
        fixture::wait(
            "the same shell and the expected attachments",
            Duration::from_secs(60),
            || {
                let viewers = desk.viewers()?;
                ensure!(
                    viewers.len() == 1 && viewers.contains_key(&pid),
                    "The shell changed"
                );
                Ok((viewers[&pid] == count).then_some(()))
            },
        )
    };

    let open_laptop = || {
        laptop.open_command(
            network
                .command(env, &fixture::bin("kade-desktop")?)
                .args(args),
        )
    };

    drop(desk_app);
    attached(0)?;
    desk.detached_build()?;

    let (reader, window) = open_laptop()?;
    attached(1)?;

    let history = laptop.check_build_history(window, pid);
    if history.is_err() {
        laptop.screenshot(Some(window), "reattached-history.png")?;
    }
    history.with_context(|| format!("After reattachment, viewers {:?}", desk.viewers()))?;

    drop(reader);
    attached(0)?;

    let (desk_app, _) = desk.open(&args)?;
    attached(1)?;
    let mut job = Job::start(&desk)?;
    desk.palette("Take pane control")?;
    owner(&desk, 0, None)?;

    let start = Instant::now();
    for round in 0.. {
        let (app, _) = open_laptop()?;

        laptop.palette("Request pane control")?;
        attached(2)?;
        let (first, leaving) = job.handoff(&desk, &laptop, &network, round)?;

        drop(app);
        attached(1)?;

        let returned = owner(&desk, 0, Some(leaving)).context("Desktop after laptop exit")?;
        job.send(&desk, &format!("handoff-{round}"))
            .with_context(|| format!("Handoff status {:?}", desk.control_status()))?;

        publisher.stop()?;
        attached(0)?;

        publisher = mesh::start_address(&mut publish)?.0;
        attached(1)?;
        owner(&desk, 0, Some(returned)).context("Desktop after publisher restart")?;
        job.send(&desk, &format!("restart-{round}"))?;

        println!(
            "round={round} elapsed={:?} received={} desk={first}->{returned}",
            start.elapsed(),
            job.received
        );
        sample("host", desk.host.as_ref().context("missing host")?)?;
        sample("desktop", &desk_app)?;
        sample("publisher", &publisher)?;

        if start.elapsed() >= duration {
            break;
        }

        for check in 0..checks {
            if start.elapsed() >= duration {
                break;
            }

            thread::sleep(Duration::from_secs(5));
            job.send(&desk, &format!("live-{round}-{check}"))?;
        }
    }

    job.send(&desk, "finish")?;
    desk.expect_shell(pid, "the same shell after the job exits")?;
    ensure!(job.log.read(&mut [0])? == 0, "Late or duplicate input");

    Ok(())
}
