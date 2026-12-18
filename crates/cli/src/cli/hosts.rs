//! Manage saved routes on this device and in the selected home directory.

use super::print_api;
use anyhow::{Context as _, Result, ensure};
use clap::{Args, Subcommand};
use kade_client::connection::ClientPool;
use kade_client::connection::hosts::{self, SavedHost, Share};
use kade_protocol::api::request::{ApiRequest, ServerRequest};
use kade_protocol::api::server::ServerInfo;
use serde::Serialize;
use std::thread;

#[derive(Args)]
pub(crate) struct Hosts {
    /// Print the host list as JSON.
    #[arg(long)]
    json: bool,
    #[command(subcommand)]
    operation: Option<Operation>,
}

#[derive(Subcommand)]
enum Operation {
    /// List saved hosts by label and key.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Save a public host key or a Kade address.
    Add {
        label: String,
        endpoint: String,
        /// Save the host on this device.
        #[arg(long)]
        local: bool,
    },
    /// Change the label or route of a saved host.
    Edit {
        host: String,
        #[arg(long)]
        label: Option<String>,
        #[arg(long)]
        endpoint: Option<String>,
    },
    /// Remove a saved host.
    Remove { host: String },
    /// Check workspace access for all saved hosts or the hosts you specify.
    Check {
        hosts: Vec<String>,
        #[arg(long)]
        json: bool,
    },
}

impl Hosts {
    pub(super) fn run(self) -> Result<()> {
        let pool = ClientPool::default();
        match self.operation.unwrap_or(Operation::List { json: false }) {
            Operation::List { json } => list(&saved(&pool)?, self.json || json),
            Operation::Add {
                label,
                endpoint,
                local,
            } => {
                print_edit(pool.add_host(SavedHost::try_new(endpoint, label)?, local)?);
                Ok(())
            }
            Operation::Edit {
                host,
                label,
                endpoint,
            } => {
                ensure!(
                    label.is_some() || endpoint.is_some(),
                    "Specify --label or --endpoint"
                );
                let saved = saved(&pool)?;
                let host = find(&saved, &host)?;
                print_edit(pool.edit_host(&host.key, label.as_deref(), endpoint.as_deref())?);
                Ok(())
            }
            Operation::Remove { host } => {
                let saved = saved(&pool)?;
                print_edit(pool.remove_host(&find(&saved, &host)?.key)?);
                Ok(())
            }
            Operation::Check { hosts, json } => {
                let saved = saved(&pool)?;
                let selected = if hosts.is_empty() {
                    saved.iter().collect()
                } else {
                    hosts
                        .iter()
                        .map(|host| find(&saved, host))
                        .collect::<Result<Vec<_>>>()?
                };
                check(&pool, &selected, self.json || json)
            }
        }
    }
}

fn saved(pool: &ClientPool) -> Result<Vec<SavedHost>> {
    match pool.refresh_hosts() {
        Ok(hosts) => Ok(hosts),
        Err(error) => {
            eprintln!("Cannot refresh saved hosts from home: {error}. Use the saved list");
            Ok(hosts::list()?)
        }
    }
}

fn find<'a>(saved: &'a [SavedHost], reference: &str) -> Result<&'a SavedHost> {
    hosts::resolve(saved, reference)?.context("Unknown saved host. See kade hosts list")
}

fn print_edit(result: Share) {
    if let Share::Pending(error) = result {
        eprintln!("Saved the change on this device. Cannot send it to home: {error}");
    }
}

#[derive(Serialize)]
struct Entry<'a> {
    label: &'a str,
    key: &'a str,
    source: &'static str,
}

impl<'a> From<&'a SavedHost> for Entry<'a> {
    fn from(host: &'a SavedHost) -> Self {
        Self {
            label: &host.label,
            key: host.key.id().as_str(),
            source: if host.key.is_shared() {
                "shared"
            } else {
                "local"
            },
        }
    }
}

fn list(hosts: &[SavedHost], json: bool) -> Result<()> {
    let entries: Vec<_> = hosts.iter().map(Entry::from).collect();
    if json {
        return print_api(&entries);
    }
    println!("label\tkey\tsource");
    for entry in entries {
        println!("{}\t{}\t{}", entry.label, entry.key, entry.source);
    }
    Ok(())
}

#[derive(Serialize)]
struct Check<'a> {
    #[serde(flatten)]
    entry: Entry<'a>,
    reachable: bool,
    detail: Option<String>,
}

fn check(pool: &ClientPool, hosts: &[&SavedHost], json: bool) -> Result<()> {
    let mut results = Vec::with_capacity(hosts.len());
    for batch in hosts.chunks(8) {
        thread::scope(|scope| {
            let rows: Vec<_> = batch
                .iter()
                .map(|&host| {
                    scope.spawn(move || {
                        let detail = pool
                            .reopen(host)
                            .and_then(|host| {
                                host.workspace_request(&ApiRequest::Server(ServerRequest::Info))?
                                    .one::<ServerInfo>(b'm')
                            })
                            .err()
                            .map(|error| error.to_string());
                        Check {
                            entry: Entry::from(host),
                            reachable: detail.is_none(),
                            detail,
                        }
                    })
                })
                .collect();
            for row in rows {
                results.push(row.join().expect("host check panicked"));
            }
        });
    }

    if json {
        return print_api(&results);
    }
    println!("label\tkey\tstatus\tdetail");
    for row in results {
        let status = if row.reachable {
            "reachable"
        } else {
            "unreachable"
        };
        println!(
            "{}\t{}\t{}\t{}",
            row.entry.label,
            row.entry.key,
            status,
            row.detail.unwrap_or_default()
        );
    }
    Ok(())
}
