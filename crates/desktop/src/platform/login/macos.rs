use super::{Preference, Registration, Status};
use crate::window::APP_ID;
use anyhow::{Context as _, Result, bail, ensure};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_foundation::{NSBundle, NSError};
use std::result::Result as NativeResult;

#[expect(unsafe_code, reason = "Load the Service Management framework on macOS")]
#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

pub(super) fn desktop() -> Result<impl Registration> {
    let bundle = NSBundle::mainBundle();
    ensure!(
        bundle
            .bundleIdentifier()
            .is_some_and(|id| id.to_string() == APP_ID)
            && bundle
                .bundleURL()
                .pathExtension()
                .is_some_and(|ext| ext.to_string() == "app"),
        "Open the installed Kade app to use launch at login."
    );
    main_app_service().map(LoginItem)
}

fn main_app_service() -> Result<Retained<AnyObject>> {
    let class =
        AnyClass::get(c"SMAppService").context("Launch at login requires macOS 13 or later.")?;
    #[expect(
        unsafe_code,
        reason = "Use Service Management without requiring macOS 13 at load time"
    )]
    // SAFETY: The SMAppService class property mainAppService returns an SMAppService.
    let service = unsafe { objc2::msg_send![class, mainAppService] };
    Ok(service)
}

trait Service {
    fn status(&self) -> Result<Status>;
    fn register(&self) -> Result<()>;
    fn unregister(&self) -> Result<()>;
}

struct LoginItem<S>(S);

impl<S: Service> Registration for LoginItem<S> {
    fn status(&self) -> Result<Status> {
        self.0.status()
    }

    fn set(&self, preference: Preference) -> Result<Status> {
        match (self.status()?, preference) {
            (Status::Disabled, Preference::Enabled) => self.0.register()?,
            (Status::Enabled | Status::RequiresApproval, Preference::Disabled) => {
                self.0.unregister()?;
            }
            (status, _) => return Ok(status),
        }
        self.status()
    }
}

impl Service for Retained<AnyObject> {
    #[expect(
        unsafe_code,
        reason = "Service Management is available through the Objective-C runtime"
    )]
    fn status(&self) -> Result<Status> {
        // SAFETY: main_app_service returns an SMAppService. Its status is an NSInteger.
        let raw: isize = unsafe { objc2::msg_send![self, status] };
        match raw {
            0 => Ok(Status::Disabled),
            1 => Ok(Status::Enabled),
            2 => Ok(Status::RequiresApproval),
            3 => bail!("macOS cannot find the installed Kade login item."),
            _ => bail!("macOS reported an unknown login item status ({raw})."),
        }
    }

    #[expect(
        unsafe_code,
        reason = "Service Management is available through the Objective-C runtime"
    )]
    fn register(&self) -> Result<()> {
        // SAFETY: The receiver is an SMAppService and the method returns BOOL with an NSError out parameter.
        let result: NativeResult<(), Retained<NSError>> =
            unsafe { objc2::msg_send![self, registerAndReturnError: _] };
        result.map_err(|error| anyhow::anyhow!("{}", error.localizedDescription()))
    }

    #[expect(
        unsafe_code,
        reason = "Service Management is available through the Objective-C runtime"
    )]
    fn unregister(&self) -> Result<()> {
        // SAFETY: The receiver is an SMAppService and the method returns BOOL with an NSError out parameter.
        let result: NativeResult<(), Retained<NSError>> =
            unsafe { objc2::msg_send![self, unregisterAndReturnError: _] };
        result.map_err(|error| anyhow::anyhow!("{}", error.localizedDescription()))
    }
}

#[cfg(test)]
mod tests {
    use super::{LoginItem, Preference, Registration as _, Service, Status};
    use anyhow::Result;
    use std::cell::Cell;

    #[test]
    fn the_native_login_item_exposes_its_status() -> Result<()> {
        if objc2::available!(macos = 13.0) {
            let service = super::main_app_service()?;
            assert!(service.class().responds_to(objc2::sel!(status)));
        }
        Ok(())
    }

    struct Fake {
        status: Cell<Status>,
        calls: Cell<u8>,
    }

    impl Service for Fake {
        fn status(&self) -> Result<Status> {
            Ok(self.status.get())
        }

        fn register(&self) -> Result<()> {
            self.calls.set(self.calls.get() + 1);
            self.status.set(Status::RequiresApproval);
            Ok(())
        }

        fn unregister(&self) -> Result<()> {
            self.calls.set(self.calls.get() + 1);
            self.status.set(Status::Disabled);
            Ok(())
        }
    }

    #[test]
    fn repeated_requests_keep_pending_approval_and_do_not_repeat_native_calls() -> Result<()> {
        let item = LoginItem(Fake {
            status: Cell::new(Status::Disabled),
            calls: Cell::new(0),
        });
        assert_eq!(item.set(Preference::Enabled)?, Status::RequiresApproval);
        assert_eq!(item.set(Preference::Enabled)?, Status::RequiresApproval);
        assert_eq!(item.set(Preference::Disabled)?, Status::Disabled);
        assert_eq!(item.set(Preference::Disabled)?, Status::Disabled);
        assert_eq!(item.0.calls.get(), 2);
        Ok(())
    }
}
