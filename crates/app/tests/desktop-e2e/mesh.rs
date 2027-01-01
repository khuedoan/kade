use super::desktop::{self, Rig};
use super::fixture::{self, Env, Process, WAIT};
use anyhow::{Context as _, Result, ensure};
use nix::net::if_;
use std::io::BufReader;
use std::num::NonZeroU16;
use std::path::Path;
use std::process::{Command, Stdio};
use std::{env, fs};

#[derive(Clone, Copy)]
pub(crate) enum Mode {
    Direct,
    Relay,
    Delayed,
    UploadOutage,
}

/// One private network stack. Dropping its owner closes all of its interfaces.
pub(crate) struct Network(Process);

impl Network {
    fn try_new() -> Result<Self> {
        let process = Process::spawn(
            fixture::command(&Env::new(), "unshare").args(["--net", "sleep", "infinity"]),
        )?;
        let id = process.0.id();
        let current = fs::read_link("/proc/self/ns/net")?;

        fixture::wait("private network namespace", WAIT, || {
            let address = fs::read_link(format!("/proc/{id}/ns/net"))?;
            Ok((address != current).then_some(()))
        })?;

        Ok(Self(process))
    }

    fn id(&self) -> String {
        self.0.0.id().to_string()
    }

    pub(crate) fn command(&self, env: &Env, executable: &Path) -> Command {
        let mut run = fixture::command(env, "nsenter");
        run.args(["-t", &self.id(), "--net", "--"]).arg(executable);
        run
    }
}

pub(crate) struct Route {
    pub host: Network,
    pub mode: Mode,
}

impl Route {
    pub(crate) fn direct() -> Result<Self> {
        let interfaces = if_::if_nameindex()?;
        ensure!(
            interfaces.iter().count() == 1
                && interfaces.iter().all(|i| i.name().to_bytes() == b"lo"),
            "Run mesh tests inside a fresh network namespace"
        );

        let route = Self {
            host: Network::try_new()?,
            mode: Mode::Direct,
        };
        route.link(None, "client0", "host0", "192.0.2.1/30", "192.0.2.2/30")?;

        Ok(route)
    }

    pub(crate) fn second_client(&self) -> Result<Network> {
        let laptop = Network::try_new()?;
        self.link(
            Some(&laptop),
            "client1",
            "host1",
            "192.0.2.5/30",
            "192.0.2.6/30",
        )?;

        Ok(laptop)
    }

    pub(crate) fn second_host(laptop: &Network) -> Result<Self> {
        let route = Self {
            host: Network::try_new()?,
            mode: Mode::Direct,
        };
        route.link(None, "client2", "host2", "192.0.2.9/30", "192.0.2.10/30")?;
        route.link(
            Some(laptop),
            "client3",
            "host3",
            "192.0.2.13/30",
            "192.0.2.14/30",
        )?;
        Ok(route)
    }

    fn link(
        &self,
        client: Option<&Network>,
        left: &str,
        right: &str,
        first: &str,
        second: &str,
    ) -> Result<()> {
        let env = Env::new();
        let ip = |network: Option<&Network>| {
            network.map_or_else(
                || fixture::command(&env, "ip"),
                |ns| ns.command(&env, Path::new("ip")),
            )
        };

        fixture::output(
            ip(None).args(["link", "add", left, "type", "veth", "peer", "name", right]),
        )?;

        for (network, name, address) in [(client, left, first), (Some(&self.host), right, second)] {
            if let Some(ns) = network {
                fixture::output(ip(None).args(["link", "set", name, "netns", &ns.id()]))?;
            }

            fixture::output(ip(network).args(["link", "set", "lo", "up"]))?;
            fixture::output(ip(network).args(["addr", "add", address, "dev", name]))?;
            fixture::output(ip(network).args(["link", "set", name, "up"]))?;
        }

        Ok(())
    }

    pub(crate) fn publisher(&self, rig: &Rig, clients: &[&Rig]) -> Result<Command> {
        let mut host_env = rig.display.env.clone();
        fixture::set(&mut host_env, "KADE_IDENTITY_FILE", rig.path("host.key"));

        let cli = fixture::bin("kade")?;
        let mut publish = self.host.command(&host_env, &cli);
        publish
            .args(["peer", "serve"])
            .arg("--session-dir")
            .arg(rig.session_dir());

        for client in clients {
            let id = client.peer_id()?;
            publish.args(["--allow", id.trim()]);
        }

        Ok(publish)
    }

    pub(crate) fn publish(&self, rig: &Rig) -> Result<(String, Process, Option<Process>)> {
        let mut publish = self.publisher(rig, &[rig])?;
        let mut relay = None;

        if matches!(self.mode, Mode::Relay) {
            let (process, url) = start_address(
                self.host
                    .command(&rig.display.env, &fixture::bin("examples/test_relay")?)
                    .arg("192.0.2.2:0"),
            )?;
            relay = Some(process);
            publish.args(["--relay-url", &url]);
        } else {
            publish.args(["--direct-only", "--port", "49153"]);
        }

        let (mut publisher, ticket) = start_address(&mut publish)?;
        if matches!(self.mode, Mode::Direct) {
            publisher.stop()?;
            publisher = start_address(&mut publish)?.0;
        }

        ensure!(
            ticket.starts_with("kade1."),
            "Publisher did not produce a public ticket"
        );

        Ok((ticket, publisher, relay))
    }
}

pub(crate) fn start_address(command: &mut Command) -> Result<(Process, String)> {
    use std::io::BufRead as _;

    let mut process = Process::spawn(command.stdout(Stdio::piped()))?;
    let stdout = process.0.stdout.take().context("Missing service stdout")?;
    ensure!(
        fixture::readable(&stdout, 18_000)?,
        "Timed out waiting for address from {command:?}"
    );

    let mut line = String::new();
    BufReader::new(stdout).read_line(&mut line)?;
    ensure!(
        !line.trim().is_empty(),
        "{command:?} stopped before publishing an address"
    );

    Ok((process, line.trim().to_owned()))
}

pub(crate) fn run(delayed: bool) -> Result<()> {
    let mut route = Route::direct()?;
    let env = Env::new();
    let in_host = |program: &str| route.host.command(&env, Path::new(program));
    let client = |program: &str| fixture::command(&env, program);

    if delayed {
        let delay = env::var("KADE_TEST_DELAY_MS")
            .unwrap_or_else(|_| "150".into())
            .parse::<NonZeroU16>()
            .context("KADE_TEST_DELAY_MS must be a positive number of milliseconds")?;
        let duration = format!("{delay}ms");
        println!("Add {delay} ms of delay in each direction");

        for (mut tc, name) in [(client("tc"), "client0"), (in_host("tc"), "host0")] {
            fixture::output(tc.args([
                "qdisc", "add", "dev", name, "root", "netem", "delay", &duration,
            ]))?;
        }

        route.mode = Mode::Delayed;
        desktop::run_mesh(&route)?;

        for (mut tc, name) in [(client("tc"), "client0"), (in_host("tc"), "host0")] {
            let stats = fixture::text(tc.args(["-s", "qdisc", "show", "dev", name]))?;
            ensure!(
                positive_counter(&stats, "Sent"),
                "No traffic traversed delayed interface {name}"
            );
        }

        println!("PASS · delayed Iroh on independent network stacks");
    } else {
        desktop::run_mesh(&route)?;
        println!("PASS · direct Iroh survives publisher restart");

        route.mode = Mode::UploadOutage;
        desktop::run_mesh(&route)?;
        println!("PASS · interrupted Iroh upload is discarded and the same shell recovers");

        route.mode = Mode::Relay;
        with_udp_blocked(|| desktop::run_mesh(&route))?;
        println!("PASS · Iroh relay fallback with direct UDP blocked");
    }

    Ok(())
}

pub(crate) fn with_udp_blocked(action: impl FnOnce() -> Result<()>) -> Result<()> {
    let env = Env::new();
    let nft = || fixture::command(&env, "nft");

    fixture::feed(
        nft().args(["-f", "-"]),
        b"table inet kade_test {
            chain output {
                type filter hook output priority 0; policy accept;
                oifname \"client0\" meta l4proto udp counter drop
            }
        }\n",
    )?;

    let result = action();
    let rules = fixture::text(nft().args(["list", "chain", "inet", "kade_test", "output"]));
    fixture::output(nft().args(["delete", "table", "inet", "kade_test"]))?;

    result?;
    ensure!(
        positive_counter(&rules?, "packets"),
        "No direct UDP attempt was blocked"
    );

    Ok(())
}

fn positive_counter(output: &str, field: &str) -> bool {
    output
        .split_whitespace()
        .collect::<Vec<_>>()
        .windows(2)
        .any(|parts| parts[0] == field && parts[1].parse::<u64>().is_ok_and(|count| count > 0))
}
