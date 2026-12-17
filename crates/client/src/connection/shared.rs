use super::{Client, OPEN_TIMEOUT, PeerId};
use crate::{Error, Result};
use kade_protocol::shared::{
    HostEdit, HostEntry, InvalidHost, MAX_HOSTS, MAX_MESSAGE_BYTES, Request, Response, SERVICE,
};
use kade_transport::iroh::address;
use std::collections::BTreeSet;
use tokio::time;

impl Client {
    /// Use the shared host list of this peer.
    ///
    /// # Errors
    /// Fails on an invalid message, a connection error, a timeout or an error reply from the
    /// host.
    pub async fn shared_async(&self, request: &Request) -> Result<Response> {
        validate_request(request)?;
        let data = serde_json::to_vec(request)?;
        if data.len() > MAX_MESSAGE_BYTES {
            return Err(Error::SharedLimit);
        }

        time::timeout(OPEN_TIMEOUT, async {
            let (mut send, mut recv) = self.service(&[SERVICE]).await?;
            send.write_all(&data).await?;
            send.finish()?;

            let reply = recv.read_bounded(MAX_MESSAGE_BYTES).await?;
            check_reply(request, serde_json::from_slice(&reply)?)
        })
        .await
        .map_err(|source| Error::Timeout("Timed out contacting the Kade home host", source))?
    }

    /// Run a shared host list request on a blocking thread.
    ///
    /// # Errors
    /// Returns the same errors as [`Self::shared_async`].
    pub fn shared(&self, request: &Request) -> Result<Response> {
        self.device().runtime().block_on(self.shared_async(request))
    }
}

pub(super) fn validate_entry(entry: &HostEntry) -> Result<PeerId> {
    let key = PeerId::from_address(entry.address())?;
    entry.validate(key.as_str())?;
    Ok(key)
}

pub(super) fn validate_request(request: &Request) -> Result<()> {
    match request {
        Request::EditHosts { edits } => {
            for edit in edits {
                match edit {
                    HostEdit::Save(entry) => {
                        validate_entry(entry)?;
                    }
                    HostEdit::Forget { id } if !address::is_host_key(id) => {
                        return Err(InvalidHost::Id.into());
                    }
                    HostEdit::Forget { .. } => (),
                }
            }
        }
        Request::Hosts => (),
    }
    Ok(())
}

fn check_reply(request: &Request, response: Response) -> Result<Response> {
    if let Response::Error(message) = response {
        return Err(Error::Shared(message));
    }
    match (request, &response) {
        (Request::Hosts, Response::Hosts(entries)) => {
            if entries.len() > MAX_HOSTS {
                return Err(Error::SharedLimit);
            }
            let mut ids = BTreeSet::new();
            for entry in entries {
                validate_entry(entry)?;
                if !ids.insert(&entry.id) {
                    return Err(InvalidHost::Duplicate.into());
                }
            }
        }
        (Request::EditHosts { .. }, Response::Saved) => (),
        _ => return Err(Error::UnexpectedReply),
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_save_acknowledges_an_edit() {
        let request = Request::EditHosts { edits: vec![] };
        assert!(matches!(
            check_reply(&request, Response::Hosts(vec![])),
            Err(Error::UnexpectedReply)
        ));
        assert!(matches!(
            check_reply(&request, Response::Saved),
            Ok(Response::Saved)
        ));
        assert!(matches!(
            check_reply(&Request::Hosts, Response::Saved),
            Err(Error::UnexpectedReply)
        ));
        assert!(matches!(
            check_reply(&Request::Hosts, Response::Error("refused".into())),
            Err(Error::Shared(_))
        ));
    }

    #[test]
    fn a_directory_cannot_assign_two_names_to_a_host() {
        let entry = HostEntry {
            id: "5866666666666666666666666666666666666666666666666666666666666666".into(),
            name: "Laptop".into(),
            route: None,
        };
        let other = HostEntry {
            name: "Office".into(),
            ..entry.clone()
        };
        check_reply(&Request::Hosts, Response::Hosts(vec![entry.clone()])).unwrap();
        assert!(matches!(
            check_reply(&Request::Hosts, Response::Hosts(vec![entry, other])),
            Err(Error::Host(InvalidHost::Duplicate))
        ));
    }
}
