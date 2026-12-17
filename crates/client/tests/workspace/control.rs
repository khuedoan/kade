use super::services::command;
use anyhow::Result;
use kade_client::control::{Delivery, Registration, Request};
use kade_client::host::Host;
use kade_protocol::api::client::prompt::{
    CLIENT_PROMPT, ClientPrompt, PROMPT_DISMISS, PROMPT_POLL, PromptAnswer,
};
use kade_protocol::api::client::{ClientSubscription, INTERACTION_POLL};
use kade_protocol::api::request::{ApiRequest, ClientRequest};
use kade_protocol::{ErrorCode, Rejection, frame};
use std::io::ErrorKind;
use std::os::unix::net::UnixStream;
use std::time::Duration;
use tokio::net::UnixListener;
use tokio::time::timeout;

const DEADLINE: Duration = Duration::from_secs(5);

struct Client {
    socket: UnixStream,
    inbox: async_channel::Receiver<Delivery>,
    registration: Registration,
    _home: tempfile::TempDir,
}

impl Client {
    async fn open() -> Result<Self> {
        let home = tempfile::tempdir()?;
        let service = UnixListener::bind(home.path().join("tty.sock"))?;
        let (tx, inbox) = async_channel::bounded(1);
        let registration =
            Registration::start(Host::directory(home.path())?, "desk".into(), false, tx);
        let (socket, _) = timeout(DEADLINE, service.accept()).await??;
        let socket = socket.into_std()?;
        socket.set_nonblocking(false)?;
        assert!(
            matches!(command(&socket)?, ApiRequest::Client(ClientRequest::Subscribe {
            client, subscription: ClientSubscription::ControlOnly
        }) if client == "desk"),
            "client granted unexpected access"
        );
        Ok(Self {
            socket,
            inbox,
            registration,
            _home: home,
        })
    }

    fn ask(&mut self, label: &str) -> Result<()> {
        let prompt = ClientPrompt::Confirm {
            label: label.into(),
        };
        frame::write_message(
            &mut self.socket,
            CLIENT_PROMPT,
            &serde_json::to_vec(&prompt)?,
        )?;
        Ok(())
    }

    async fn show(&mut self) -> Result<async_channel::Sender<PromptAnswer>> {
        self.ask("Continue?")?;
        let delivery = timeout(DEADLINE, self.inbox.recv()).await??;
        let (Request::Prompt(_, answer), reply) = delivery
            .accept(Some(&self.registration))
            .expect("active subscription")
        else {
            anyhow::bail!("Expected a prompt");
        };
        reply.finish(Ok::<_, String>(()));
        assert_eq!(
            frame::read_frame(&mut self.socket)?,
            (b'x', vec![]),
            "prompt was not acknowledged"
        );
        Ok(answer)
    }
}

#[tokio::test]
async fn dismissal_on_another_device_closes_only_the_matching_prompt() -> Result<()> {
    let mut client = Client::open().await?;
    client.ask("")?;
    let (code, reason) = frame::read_frame(&mut client.socket)?;
    assert_eq!(code, b'e');
    assert_eq!(Rejection::decode(&reason)?.code, ErrorCode::InvalidRequest);
    assert!(client.inbox.is_empty());

    let stale = client.show().await?;
    frame::write_frame(&mut client.socket, PROMPT_POLL, &[])?;
    assert_eq!(frame::read_frame(&mut client.socket)?, (b'h', vec![]));
    frame::write_frame(&mut client.socket, PROMPT_DISMISS, &[])?;
    timeout(DEADLINE, stale.closed()).await?;
    let current = client.show().await?;
    assert!(stale.try_send(PromptAnswer::Confirm(false)).is_err());
    current.try_send(PromptAnswer::Confirm(true))?;
    frame::write_frame(&mut client.socket, PROMPT_POLL, &[])?;
    let (code, data) = frame::read_frame(&mut client.socket)?;
    assert_eq!(code, b'm');
    assert_eq!(
        serde_json::from_slice::<PromptAnswer>(&data)?,
        PromptAnswer::Confirm(true)
    );
    timeout(DEADLINE, current.closed()).await?;
    Ok(())
}

#[tokio::test]
async fn a_control_only_subscription_cannot_disclose_interactions() -> Result<()> {
    let mut client = Client::open().await?;
    frame::write_frame(&mut client.socket, INTERACTION_POLL, &[])?;
    let error =
        frame::read_frame(&mut client.socket).expect_err("client disclosed interaction data");
    assert_eq!(error.kind(), ErrorKind::UnexpectedEof);
    Ok(())
}
