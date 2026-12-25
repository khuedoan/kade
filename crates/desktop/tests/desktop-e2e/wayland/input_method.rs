//! Drive Sway's input method protocol on the private test seat.

use super::{Desktop, Seat};
use crate::fixture;
use anyhow::Result;
use std::ops::Range;
use std::os::unix::net::UnixStream;
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, delegate_noop};
use wayland_protocols_misc::zwp_input_method_v2::client::zwp_input_method_manager_v2::ZwpInputMethodManagerV2;
use wayland_protocols_misc::zwp_input_method_v2::client::zwp_input_method_v2::{
    Event, ZwpInputMethodV2,
};

delegate_noop!(Seat: ignore ZwpInputMethodManagerV2);

impl Dispatch<ZwpInputMethodV2, ()> for Seat {
    fn event(
        seat: &mut Self,
        _: &ZwpInputMethodV2,
        event: Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            Event::Activate => seat.active = true,
            Event::Deactivate => seat.active = false,
            Event::Done => seat.serial = seat.serial.wrapping_add(1),
            Event::Unavailable => panic!("The private Wayland seat already has an input method"),
            _ => (),
        }
    }
}

pub(crate) struct InputMethod {
    method: ZwpInputMethodV2,
    queue: EventQueue<Seat>,
    seat: Seat,
}

impl Desktop {
    pub(crate) fn input_method(&self) -> Result<InputMethod> {
        let connection = Connection::from_socket(UnixStream::connect(self.socket_path())?)?;
        let (globals, mut queue) = registry_queue_init::<Seat>(&connection)?;
        let handle = queue.handle();

        let device = globals.bind::<WlSeat, _, _>(&handle, 1..=1, ())?;
        let method = globals
            .bind::<ZwpInputMethodManagerV2, _, _>(&handle, 1..=1, ())?
            .get_input_method(&device, &handle, ());

        let mut seat = Seat::default();
        queue.roundtrip(&mut seat)?;

        Ok(InputMethod {
            method,
            queue,
            seat,
        })
    }
}

impl InputMethod {
    pub(crate) fn update(
        &mut self,
        commit: Option<&str>,
        preedit: &str,
        selection: Range<i32>,
    ) -> Result<()> {
        fixture::until("Kade to enable the input method", || {
            self.queue.roundtrip(&mut self.seat)?;
            Ok(self.seat.active && self.seat.serial != 0)
        })?;

        if let Some(text) = commit {
            self.method.commit_string(text.to_owned());
        }

        self.method
            .set_preedit_string(preedit.to_owned(), selection.start, selection.end);
        self.method.commit(self.seat.serial);
        self.queue.roundtrip(&mut self.seat)?;

        Ok(())
    }
}
