use super::Destination;
use anyhow::{Result, bail};
use mlua::{Function, Lua, RegistryKey, Table};
use serde_json::Value;
use std::cell::RefCell;
use std::io::{BufReader, Write};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

const MAX_REGISTRATIONS: usize = 64;
const MAX_TIMER_MS: u64 = 24 * 60 * 60 * 1_000;

pub(super) struct EventLoop(Rc<RefCell<Schedule>>);

impl EventLoop {
    pub(super) fn install(lua: &Lua, kade: &Table) -> mlua::Result<Self> {
        let state = Rc::new(RefCell::new(Schedule::default()));

        let events = Rc::clone(&state);
        kade.set(
            "on",
            lua.create_function(move |lua, (kind, callback): (String, Function)| {
                if kind.is_empty() || kind.len() > 64 {
                    return Err(super::external("Expected a workspace event kind"));
                }

                let mut state = events.borrow_mut();
                state.check_capacity()?;
                let key = lua.create_registry_value(callback)?;

                if state.subscription.is_none() {
                    match Subscription::start(&super::host(lua)) {
                        Ok(subscription) => state.subscription = Some(subscription),
                        Err(error) => {
                            lua.remove_registry_value(key)?;
                            return Err(super::external(error));
                        }
                    }
                }

                Ok(state.add(Trigger::Event(kind), key))
            })?,
        )?;

        for (name, repeat) in [("after", false), ("every", true)] {
            let timers = Rc::clone(&state);
            kade.set(
                name,
                lua.create_function(move |lua, (milliseconds, callback): (u64, Function)| {
                    if !(1..=MAX_TIMER_MS).contains(&milliseconds) {
                        return Err(super::external(
                            "Expected a timer duration from 1 to 86400000 ms",
                        ));
                    }

                    let mut state = timers.borrow_mut();
                    state.check_capacity()?;

                    let duration = Duration::from_millis(milliseconds);
                    let trigger = Trigger::Timer {
                        deadline: Instant::now() + duration,
                        interval: repeat.then_some(duration),
                    };

                    Ok(state.add(trigger, lua.create_registry_value(callback)?))
                })?,
            )?;
        }

        let cancelled = Rc::clone(&state);
        kade.set(
            "cancel",
            lua.create_function(move |lua, id: i64| cancelled.borrow_mut().cancel(lua, id))?,
        )?;

        let stopped = Rc::clone(&state);
        kade.set(
            "stop",
            lua.create_function(move |_, ()| {
                stopped.borrow_mut().stopped = true;
                Ok(())
            })?,
        )?;

        Ok(Self(state))
    }

    pub(super) fn run(&self, lua: &Lua) -> mlua::Result<()> {
        loop {
            self.fire_timers(lua)?;

            let event = {
                let state = self.0.borrow();
                if state.stopped || state.entries.is_empty() {
                    return Ok(());
                }

                state.wait().map_err(super::external)?
            };

            if let Some(event) = event {
                self.dispatch(lua, &event)?;
            }
        }
    }

    fn fire_timers(&self, lua: &Lua) -> mlua::Result<()> {
        let now = Instant::now();
        let due: Vec<_> = self
            .0
            .borrow()
            .entries
            .iter()
            .filter_map(|entry| match entry.trigger {
                Trigger::Timer { deadline, interval } if deadline <= now => {
                    Some((entry.id, interval))
                }
                _ => None,
            })
            .collect();

        for (id, interval) in due {
            let callback = self.0.borrow().callback(lua, id)?;
            let Some(callback) = callback else {
                continue;
            };

            if interval.is_none() {
                self.0.borrow_mut().cancel(lua, id)?;
            }
            callback.call::<()>(())?;

            if let Some(interval) = interval
                && let Some(entry) = self.0.borrow_mut().entries.iter_mut().find(|e| e.id == id)
            {
                entry.trigger = Trigger::Timer {
                    deadline: Instant::now() + interval,
                    interval: Some(interval),
                };
            }
        }

        Ok(())
    }

    fn dispatch(&self, lua: &Lua, event: &Value) -> mlua::Result<()> {
        use mlua::LuaSerdeExt as _;

        let kind = event["kind"]
            .as_str()
            .ok_or_else(|| super::external("Missing workspace event kind"))?;
        let matching: Vec<_> = self
            .0
            .borrow()
            .entries
            .iter()
            .filter_map(|entry| match &entry.trigger {
                Trigger::Event(matches) if matches == kind || matches == "*" => Some(entry.id),
                _ => None,
            })
            .collect();

        for id in matching {
            let callback = self.0.borrow().callback(lua, id)?;
            if let Some(callback) = callback {
                callback.call::<()>(lua.to_value(event)?)?;
            }
        }

        Ok(())
    }
}

enum Trigger {
    Event(String),
    Timer {
        deadline: Instant,
        interval: Option<Duration>,
    },
}

struct Registration {
    id: i64,
    trigger: Trigger,
    callback: RegistryKey,
}

#[derive(Default)]
struct Schedule {
    entries: Vec<Registration>,
    next_id: i64,
    stopped: bool,
    subscription: Option<Subscription>,
}

impl Schedule {
    fn check_capacity(&self) -> mlua::Result<()> {
        if self.stopped {
            return Err(super::external("The script has stopped its event loop"));
        }
        if self.entries.len() >= MAX_REGISTRATIONS || self.next_id == i64::MAX {
            return Err(super::external("Lua event handler and timer limit reached"));
        }

        Ok(())
    }

    fn add(&mut self, trigger: Trigger, callback: RegistryKey) -> i64 {
        self.next_id += 1;
        let id = self.next_id;
        self.entries.push(Registration {
            id,
            trigger,
            callback,
        });

        id
    }

    fn cancel(&mut self, lua: &Lua, id: i64) -> mlua::Result<bool> {
        let Some(index) = self.entries.iter().position(|entry| entry.id == id) else {
            return Ok(false);
        };

        let entry = self.entries.remove(index);
        if matches!(entry.trigger, Trigger::Event(_))
            && !self
                .entries
                .iter()
                .any(|e| matches!(e.trigger, Trigger::Event(_)))
        {
            self.subscription = None;
        }

        lua.remove_registry_value(entry.callback)?;
        Ok(true)
    }

    fn callback(&self, lua: &Lua, id: i64) -> mlua::Result<Option<Function>> {
        if self.stopped {
            return Ok(None);
        }

        self.entries
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| lua.registry_value(&entry.callback))
            .transpose()
    }

    fn wait(&self) -> Result<Option<Value>> {
        let delay = self
            .entries
            .iter()
            .filter_map(|entry| match entry.trigger {
                Trigger::Timer { deadline, .. } => Some(deadline),
                Trigger::Event(_) => None,
            })
            .min()
            .map(|deadline| deadline.saturating_duration_since(Instant::now()));

        if let Some(subscription) = &self.subscription {
            return subscription.wait(delay);
        }

        if let Some(delay) = delay {
            thread::sleep(delay);
        }
        Ok(None)
    }
}

struct Subscription {
    inbox: Receiver<Result<Value>>,
    _writer: Box<dyn Write + Send>,
}

impl Subscription {
    fn start(host: &Destination) -> Result<Self> {
        let stream = super::subscribe(host, None)?;
        let mut read = BufReader::new(stream.read);
        let (send, inbox) = mpsc::sync_channel(128);

        thread::Builder::new()
            .name("kade-lua-events".into())
            .spawn(move || {
                loop {
                    let event = super::next_event(&mut read);
                    let failed = event.is_err();
                    if send.send(event).is_err() || failed {
                        break;
                    }
                }
            })?;

        Ok(Self {
            inbox,
            _writer: stream.write,
        })
    }

    fn wait(&self, delay: Option<Duration>) -> Result<Option<Value>> {
        let message = delay.map_or_else(
            || self.inbox.recv().map_err(RecvTimeoutError::from),
            |delay| self.inbox.recv_timeout(delay),
        );

        match message {
            Ok(event) => event.map(Some),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => bail!("Workspace event stream closed"),
        }
    }
}
