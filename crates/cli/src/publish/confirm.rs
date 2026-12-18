//! Compare codes and answer pairing requests on the publisher console.

use anyhow::Result;
use clap::Parser;
use kade_server::publisher::{Confirmations, PairingEvent, Publisher};
use std::io::{self, BufRead as _};
use std::thread;

pub(super) fn start(publisher: &mut Publisher) {
    let Some((owner, mut events)) = publisher.confirmations() else {
        return;
    };
    eprintln!(
        "Compare the codes within five minutes. Use pending, accept CODE, reject CODE, or cancel."
    );
    thread::spawn(move || read_commands(&owner));
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            match event {
                PairingEvent::Pending(code, peer) => eprintln!("Pending {code} {peer}"),
                PairingEvent::Paired(peer) => eprintln!("Paired {peer}"),
                PairingEvent::Denied(peer) => {
                    eprintln!("No response or invitation closed. Device {peer} was not paired.");
                }
                PairingEvent::Failed(error) => {
                    eprintln!("Kade cannot save paired device: {error:#}");
                }
            }
        }
    });
}

#[derive(Parser)]
#[command(no_binary_name = true, disable_help_subcommand = true)]
enum Decision {
    Pending,
    Accept { code: String },
    Reject { code: String },
    Cancel,
}

fn read_commands(owner: &Confirmations) {
    for line in io::stdin().lock().lines().map_while(io::Result::ok) {
        match decide(owner, &line) {
            Ok(true) => return,
            Ok(false) => (),
            Err(error) => eprintln!("{error:#}"),
        }
    }
    if owner.cancel().is_ok() {
        eprintln!("Invitation canceled because the publisher input closed.");
    }
}

fn decide(owner: &Confirmations, line: &str) -> Result<bool> {
    match Decision::try_parse_from(line.split_whitespace())? {
        Decision::Pending => {
            let pending = owner.pending()?;
            for (code, peer) in &pending {
                eprintln!("Pending {code} {peer}");
            }
            eprintln!("{} pending requests", pending.len());
        }
        Decision::Accept { code } => owner.accept(&code)?,
        Decision::Reject { code } => eprintln!("Rejected {}", owner.reject(&code)?),
        Decision::Cancel => {
            owner.cancel()?;
            eprintln!("Invitation canceled");
            return Ok(true);
        }
    }
    Ok(false)
}
