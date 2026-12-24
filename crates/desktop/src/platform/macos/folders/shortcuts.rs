//! Pass in-process App Intents to the existing native request owners.

use super::{Destination, OpenFolder, OpenRequest, open};
use crate::platform::macos::scripting::ShortcutScript;
use anyhow::{Context as _, Result, ensure};
use async_channel::Sender;
use block2::{Block, RcBlock};
use gpui::AsyncApp;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{MainThreadMarker, Message as _, msg_send};
use objc2_foundation::{NSArray, NSDictionary, NSString, NSURL};
use std::ptr;

type Value = Retained<AnyObject>;
type Arguments = NSDictionary<NSString, AnyObject>;
type Complete = dyn Fn(*const AnyObject, *const NSString);

pub(super) struct Shortcut {
    action: Action,
    complete: RcBlock<Complete>,
}

enum Action {
    Script(ShortcutScript),
    Folders(Vec<OpenFolder>),
}

pub(super) fn install(sender: Sender<OpenRequest>) {
    let Some(runtime) = AnyClass::get(c"KadeShortcutRuntime") else {
        return;
    };
    let _main = MainThreadMarker::new().expect("App Intents are installed on the main thread");
    let handler = RcBlock::new(
        move |code: u32,
              direct: Option<&AnyObject>,
              args: Option<&Arguments>,
              complete: &Block<Complete>| {
            let queued =
                Action::decode(code, direct.map(AnyObject::retain), args).and_then(|action| {
                    let request = OpenRequest::Shortcut(Shortcut {
                        action,
                        complete: complete.copy(),
                    });
                    super::native::send(&sender, request)
                });
            if let Err(error) = queued {
                finish(complete, Err(error));
            }
        },
    );

    #[expect(
        unsafe_code,
        reason = "The Swift runtime receives the Objective-C block"
    )]
    // SAFETY: KadeShortcutRuntime.install: has the matching block signature.
    // It stores the block on the main actor.
    unsafe {
        let (): () = msg_send![runtime, install: &*handler];
    }
}

impl Action {
    fn decode(code: u32, direct: Option<Value>, args: Option<&Arguments>) -> Result<Self> {
        if &code.to_be_bytes() != b"OpFd" {
            return ShortcutScript::decode(code, direct, args).map(Self::Script);
        }

        let urls = direct
            .and_then(|value| value.downcast::<NSArray<AnyObject>>().ok())
            .context("Select local folders")?;
        ensure!(urls.count() != 0, "Select local folders");
        let folders = urls
            .iter()
            .map(|url| {
                let url = url
                    .downcast::<NSURL>()
                    .ok()
                    .context("Expected a folder URL")?;
                OpenFolder::from_url(&url, Destination::Tab)
            })
            .collect::<Result<_>>()?;
        Ok(Self::Folders(folders))
    }

    async fn run(self, cx: &mut AsyncApp) -> Result<Option<Value>> {
        match self {
            Self::Script(script) => script.run(cx).await,
            Self::Folders(folders) => {
                for folder in &folders {
                    folder.ensure_available()?;
                }
                for folder in folders {
                    open(folder, cx).await?;
                }
                Ok(None)
            }
        }
    }
}

impl Shortcut {
    pub(super) async fn run(self, cx: &mut AsyncApp) {
        let result = self.action.run(cx).await;
        finish(&self.complete, result);
    }
}

fn finish(complete: &Block<Complete>, result: Result<Option<Value>>) {
    match result {
        Ok(value) => complete.call((
            value.as_deref().map_or(ptr::null(), ptr::from_ref),
            ptr::null(),
        )),
        Err(error) => complete.call((
            ptr::null(),
            ptr::from_ref(&*NSString::from_str(&error.to_string())),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn folder_request(urls: &[&NSURL]) -> Result<Action> {
        let value = NSArray::from_slice(urls).into_super().into_super();
        Action::decode(u32::from_be_bytes(*b"OpFd"), Some(value), None)
    }

    #[test]
    fn shortcut_folders_require_a_nonempty_list_of_local_file_urls() -> Result<()> {
        let root = tempfile::tempdir()?;
        let other = root.path().join("folder #2");
        fs::create_dir(&other)?;
        let first = NSURL::from_file_path(root.path()).context("Test folder URL")?;
        let second = NSURL::from_file_path(&other).context("Test folder URL")?;
        let Action::Folders(folders) = folder_request(&[&first, &second])? else {
            anyhow::bail!("Expected folders");
        };
        assert_eq!(folders.len(), 2, "one tab per folder");
        assert_eq!(folders[0].directory.path(), root.path(), "first folder");
        assert_eq!(folders[1].directory.path(), other, "second folder");
        assert!(folder_request(&[]).is_err(), "empty folder list");

        let remote = NSURL::URLWithString(&NSString::from_str("file://example.com/tmp"))
            .context("Test nonlocal URL")?;
        assert!(
            folder_request(&[&first, &remote]).is_err(),
            "nonlocal folder"
        );
        assert!(
            Action::decode(u32::from_be_bytes(*b"RunC"), None, None).is_err(),
            "missing command"
        );
        Ok(())
    }
}
