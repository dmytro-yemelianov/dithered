//! ditherGL microkernel.
//!
//! A QNX-style message-passing kernel that runs inside one process, so it also works on
//! `wasm32` where there are no processes:
//!
//! | QNX                              | here                                                    |
//! |----------------------------------|---------------------------------------------------------|
//! | `MsgSend`/`MsgReceive`/`MsgReply`| [`Context::call`] / [`Kernel::call`]: one request, exactly one reply |
//! | path namespace (`/dev/...`)      | flat command namespace; each command belongs to one service |
//! | pulses                           | [`Event`]s, queued and delivered to subscribers after the current call |
//! | shared memory objects            | [`Attachment`]s: `Arc` payloads moved without copying (frames, images) |
//! | worker threads                   | [`Context::spawn`]: native threads; inline on wasm       |
//! | HA manager                       | supervised services are rebuilt from their factory after a panic |
//!
//! Every call is validated against the command's JSON Schema before the owning service runs,
//! so the UI, hotkeys, scripts and agents all go through the same checks.

mod schema;

use std::any::Any;
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

pub use schema::CommandSpec;
pub use serde_json::{json, Value};

/// Zero-copy payload carried by a reply or an event (the "shared memory" of the kernel).
pub type Attachment = Arc<dyn Any + Send + Sync>;

/// A failed call. Codes follow JSON-RPC so transports can pass them through unchanged.
#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub code: i32,
    pub message: String,
    pub data: Option<Value>,
}

impl Error {
    pub const NOT_FOUND: i32 = -32601;
    pub const INVALID_PARAMS: i32 = -32602;
    pub const FAILED: i32 = -32000;
    /// A service sent a message to itself, directly or through a chain (QNX would deadlock).
    pub const BUSY: i32 = -32001;

    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), data: None }
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(Self::INVALID_PARAMS, message)
    }
    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(Self::FAILED, message)
    }
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(Self::NOT_FOUND, message)
    }
    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }
    pub fn to_json(&self) -> Value {
        let mut v = json!({"code": self.code, "message": self.message});
        if let Some(d) = &self.data {
            v["data"] = d.clone();
        }
        v
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}

impl std::error::Error for Error {}

/// An asynchronous notification (a QNX pulse).
#[derive(Clone)]
pub struct Event {
    pub topic: String,
    pub data: Value,
    pub attachment: Option<Attachment>,
    /// Set for job results: the event goes only to the service that spawned the job.
    pub error: Option<Error>,
    to: Option<usize>,
}

impl Event {
    pub fn new(topic: impl Into<String>, data: Value) -> Self {
        Self { topic: topic.into(), data, attachment: None, error: None, to: None }
    }
    pub fn with_attachment(mut self, attachment: Attachment) -> Self {
        self.attachment = Some(attachment);
        self
    }
    /// The attachment as a concrete type.
    pub fn get<T: Any + Send + Sync>(&self) -> Option<Arc<T>> {
        self.attachment.clone().and_then(|a| a.downcast::<T>().ok())
    }
}

impl std::fmt::Debug for Event {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Event")
            .field("topic", &self.topic)
            .field("data", &self.data)
            .field("attachment", &self.attachment.is_some())
            .field("error", &self.error)
            .finish()
    }
}

/// `"*"` matches everything, `"asset.*"` matches a prefix, anything else matches exactly.
pub fn topic_matches(pattern: &str, topic: &str) -> bool {
    pattern == "*" || pattern == topic || pattern.strip_suffix('*').is_some_and(|prefix| topic.starts_with(prefix))
}

/// A server in the kernel. Services own their state; other services reach it only through
/// commands (mutations) and typed read-only queries ([`Context::query`]).
pub trait Service: Any {
    fn name(&self) -> &'static str;
    /// Commands this service serves. Names are global and must be unique across services.
    fn commands(&self) -> Vec<CommandSpec> {
        Vec::new()
    }
    /// Runs one command. `params` are already validated, with defaults filled in.
    fn handle(&mut self, cx: &mut Context<'_>, method: &str, params: Value) -> Result<Value, Error> {
        let _ = (cx, params);
        Err(Error::not_found(format!("{} does not handle {method}", self.name())))
    }
    /// Event topic patterns this service wants (see [`topic_matches`]).
    fn subscriptions(&self) -> Vec<&'static str> {
        Vec::new()
    }
    fn on_event(&mut self, cx: &mut Context<'_>, event: &Event) {
        let _ = (cx, event);
    }
    /// Called once per frame, before events are delivered.
    fn tick(&mut self, cx: &mut Context<'_>) {
        let _ = cx;
    }
}

/// Result of a background job: a value and an optional zero-copy payload.
pub type JobOutput = Result<(Value, Option<Attachment>), Error>;

struct JobDone {
    to: usize,
    topic: String,
    output: JobOutput,
}

type Factory = Box<dyn Fn() -> Box<dyn Service>>;
type Waker = Arc<dyn Fn() + Send + Sync>;

struct Slot {
    name: &'static str,
    service: Option<Box<dyn Service>>,
    factory: Option<Factory>,
    subscriptions: Vec<&'static str>,
    restarts: u32,
}

struct Route {
    slot: usize,
    spec: CommandSpec,
}

/// Everything a running handler can reach: other services, the event queue and jobs.
pub struct Context<'a> {
    slots: &'a mut Vec<Slot>,
    routes: &'a HashMap<String, Route>,
    events: &'a mut VecDeque<Event>,
    jobs: &'a Sender<JobDone>,
    waker: &'a Option<Waker>,
    now: f64,
    current: usize,
}

impl Context<'_> {
    /// Sends a command and waits for its reply (`MsgSend`). Calling back into a service that
    /// is already handling a message returns [`Error::BUSY`] instead of deadlocking.
    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, Error> {
        dispatch(self.slots, self.routes, self.events, self.jobs, self.waker, self.now, method, params)
    }

    /// Queues an event for subscribers; it is delivered after the current call returns.
    pub fn publish(&mut self, topic: impl Into<String>, data: Value) {
        self.events.push_back(Event::new(topic, data));
    }

    /// Like [`publish`](Self::publish), with a zero-copy payload.
    pub fn publish_with(&mut self, topic: impl Into<String>, data: Value, attachment: Attachment) {
        self.events.push_back(Event::new(topic, data).with_attachment(attachment));
    }

    /// Runs `job` off the frame loop. Its result comes back to this service only, as an
    /// event with the given topic (and `error` set if it failed). Inline on wasm.
    pub fn spawn<F>(&mut self, topic: &str, job: F)
    where
        F: FnOnce() -> JobOutput + Send + 'static,
    {
        let (to, topic) = (self.current, topic.to_owned());
        #[cfg(not(target_arch = "wasm32"))]
        {
            let tx = self.jobs.clone();
            let waker = self.waker.clone();
            std::thread::Builder::new()
                .name(format!("job:{topic}"))
                .spawn(move || {
                    let output = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job))
                        .unwrap_or_else(|p| Err(Error::failed(format!("job panicked: {}", panic_message(&*p)))));
                    let _ = tx.send(JobDone { to, topic, output });
                    if let Some(w) = waker {
                        w();
                    }
                })
                .expect("spawn job thread");
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = self.jobs.send(JobDone { to, topic, output: job() });
        }
    }

    /// Read-only access to another service's state (not the caller's own: it is busy).
    pub fn query<T: Service>(&self) -> Option<&T> {
        find::<T>(self.slots)
    }

    /// Seconds since the kernel started, as given to the last [`Kernel::pump`].
    pub fn now(&self) -> f64 {
        self.now
    }

    /// Asks the host to run another frame soon (e.g. while an animation is playing).
    pub fn wake(&self) {
        if let Some(w) = self.waker {
            w();
        }
    }
}

fn find<T: Service>(slots: &[Slot]) -> Option<&T> {
    slots.iter().find_map(|s| {
        let any: &dyn Any = s.service.as_deref()?;
        any.downcast_ref::<T>()
    })
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".into())
}

/// Runs `f` with the service in `slot` taken out of the table, so the handler can call other
/// services. A panic rebuilds a supervised service from its factory.
fn with_service<R>(
    slots: &mut Vec<Slot>,
    slot: usize,
    events: &mut VecDeque<Event>,
    f: impl FnOnce(&mut dyn Service, &mut Vec<Slot>, &mut VecDeque<Event>) -> R,
) -> Result<R, Error> {
    let name = slots[slot].name;
    let mut service = slots[slot]
        .service
        .take()
        .ok_or_else(|| Error::new(Error::BUSY, format!("service '{name}' is busy (re-entrant message)")))?;
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(service.as_mut(), slots, events)));
    match outcome {
        Ok(r) => {
            slots[slot].service = Some(service);
            Ok(r)
        }
        Err(payload) => {
            let msg = panic_message(&*payload);
            let s = &mut slots[slot];
            let restarted = if let Some(factory) = &s.factory {
                s.service = Some(factory());
                s.restarts += 1;
                true
            } else {
                s.service = Some(service);
                false
            };
            log::error!("service '{name}' panicked: {msg} (restarted: {restarted})");
            events.push_back(Event::new(
                "kernel.service_panicked",
                json!({"service": name, "message": msg, "restarted": restarted}),
            ));
            Err(Error::failed(format!("service '{name}' crashed: {msg}")).with_data(json!({"restarted": restarted})))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch(
    slots: &mut Vec<Slot>,
    routes: &HashMap<String, Route>,
    events: &mut VecDeque<Event>,
    jobs: &Sender<JobDone>,
    waker: &Option<Waker>,
    now: f64,
    method: &str,
    params: Value,
) -> Result<Value, Error> {
    let route = routes.get(method).ok_or_else(|| Error::not_found(format!("Unknown command: {method}")))?;
    let params = route.spec.validate(params)?;
    let slot = route.slot;
    with_service(slots, slot, events, |service, slots, events| {
        let mut cx = Context { slots, routes, events, jobs, waker, now, current: slot };
        service.handle(&mut cx, method, params)
    })?
}

/// The kernel: service table, command routes, event queue and job results.
pub struct Kernel {
    slots: Vec<Slot>,
    routes: HashMap<String, Route>,
    events: VecDeque<Event>,
    jobs_tx: Sender<JobDone>,
    jobs_rx: Receiver<JobDone>,
    listeners: Vec<(String, Sender<Event>)>,
    waker: Option<Waker>,
    now: f64,
}

impl Default for Kernel {
    fn default() -> Self {
        Self::new()
    }
}

/// Upper bound on events delivered per pump, so an event loop between services cannot hang a frame.
const MAX_EVENTS_PER_PUMP: usize = 10_000;

impl Kernel {
    pub fn new() -> Self {
        let (jobs_tx, jobs_rx) = channel();
        Self {
            slots: Vec::new(),
            routes: HashMap::new(),
            events: VecDeque::new(),
            jobs_tx,
            jobs_rx,
            listeners: Vec::new(),
            waker: None,
            now: 0.0,
        }
    }

    /// Adds a service. Panics if one of its command names is already taken.
    pub fn register<S: Service>(&mut self, service: S) -> &mut Self {
        self.add(Box::new(service), None)
    }

    /// Adds a service that the kernel rebuilds with `factory` if it panics.
    pub fn register_supervised<S: Service, F: Fn() -> S + 'static>(&mut self, factory: F) -> &mut Self {
        let first = Box::new(factory());
        self.add(first, Some(Box::new(move || Box::new(factory()) as Box<dyn Service>)))
    }

    fn add(&mut self, service: Box<dyn Service>, factory: Option<Factory>) -> &mut Self {
        let slot = self.slots.len();
        for spec in service.commands() {
            let name = spec.name.clone();
            if let Some(prev) = self.routes.insert(name.clone(), Route { slot, spec }) {
                panic!("command '{name}' registered by both '{}' and '{}'", self.slots[prev.slot].name, service.name());
            }
        }
        self.slots.push(Slot {
            name: service.name(),
            subscriptions: service.subscriptions(),
            service: Some(service),
            factory,
            restarts: 0,
        });
        self
    }

    /// Called from any thread (job threads, API server) to make the host run a frame.
    pub fn set_waker(&mut self, waker: impl Fn() + Send + Sync + 'static) {
        self.waker = Some(Arc::new(waker));
    }

    pub fn waker(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
        self.waker.clone()
    }

    /// Validates and runs a command, then delivers the events it caused, so the reply and
    /// the rest of the system agree when this returns.
    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, Error> {
        let result = dispatch(
            &mut self.slots,
            &self.routes,
            &mut self.events,
            &self.jobs_tx,
            &self.waker,
            self.now,
            method,
            params,
        );
        self.deliver_events();
        result
    }

    /// Every command, sorted by name (`commands.list`).
    pub fn describe(&self) -> Vec<Value> {
        let mut names: Vec<&String> = self.routes.keys().collect();
        names.sort();
        names.into_iter().map(|n| self.routes[n].spec.describe()).collect()
    }

    pub fn command(&self, name: &str) -> Option<&CommandSpec> {
        self.routes.get(name).map(|r| &r.spec)
    }

    /// Service names in registration order, with how often each was restarted.
    pub fn services(&self) -> Vec<(&'static str, u32)> {
        self.slots.iter().map(|s| (s.name, s.restarts)).collect()
    }

    pub fn publish(&mut self, topic: impl Into<String>, data: Value) {
        self.events.push_back(Event::new(topic, data));
    }

    pub fn publish_with(&mut self, topic: impl Into<String>, data: Value, attachment: Attachment) {
        self.events.push_back(Event::new(topic, data).with_attachment(attachment));
    }

    /// Copies of matching events for code outside the kernel (UI notices, API event streams).
    pub fn listen(&mut self, pattern: impl Into<String>) -> Receiver<Event> {
        let (tx, rx) = channel();
        self.listeners.push((pattern.into(), tx));
        rx
    }

    /// Delivers the queued events now, without ticking the services.
    pub fn deliver(&mut self) {
        self.deliver_events();
    }

    /// One frame: collect finished jobs, tick every service, deliver queued events.
    pub fn pump(&mut self, now: f64) {
        self.now = now;
        while let Ok(done) = self.jobs_rx.try_recv() {
            let (data, attachment, error) = match done.output {
                Ok((v, a)) => (v, a, None),
                Err(e) => (Value::Null, None, Some(e)),
            };
            self.events.push_back(Event { topic: done.topic, data, attachment, error, to: Some(done.to) });
        }
        for slot in 0..self.slots.len() {
            let (routes, events, jobs, waker, now) =
                (&self.routes, &mut self.events, &self.jobs_tx, &self.waker, self.now);
            let _ = with_service(&mut self.slots, slot, events, |service, slots, events| {
                let mut cx = Context { slots, routes, events, jobs, waker, now, current: slot };
                service.tick(&mut cx);
            });
        }
        self.deliver_events();
    }

    fn deliver_events(&mut self) {
        let mut delivered = 0;
        while let Some(event) = self.events.pop_front() {
            delivered += 1;
            if delivered > MAX_EVENTS_PER_PUMP {
                log::error!("event storm: dropping {} queued events", self.events.len() + 1);
                self.events.clear();
                break;
            }
            self.listeners.retain(|(pattern, tx)| {
                !topic_matches(pattern, &event.topic) || event.to.is_some() || tx.send(event.clone()).is_ok()
            });
            for slot in 0..self.slots.len() {
                let wanted = match event.to {
                    Some(to) => to == slot,
                    None => self.slots[slot].subscriptions.iter().any(|p| topic_matches(p, &event.topic)),
                };
                if !wanted {
                    continue;
                }
                let (routes, events, jobs, waker, now) =
                    (&self.routes, &mut self.events, &self.jobs_tx, &self.waker, self.now);
                let _ = with_service(&mut self.slots, slot, events, |service, slots, events| {
                    let mut cx = Context { slots, routes, events, jobs, waker, now, current: slot };
                    service.on_event(&mut cx, &event);
                });
            }
        }
    }

    /// Typed read-only access for the host (UI drawing, rendering).
    pub fn service<T: Service>(&self) -> Option<&T> {
        find::<T>(&self.slots)
    }

    /// Typed mutable access for the host only, for resources the kernel can't own (the GL
    /// context). Application state changes go through [`call`](Self::call).
    pub fn service_mut<T: Service>(&mut self) -> Option<&mut T> {
        self.slots.iter_mut().find_map(|s| {
            let any: &mut dyn Any = s.service.as_deref_mut()?;
            any.downcast_mut::<T>()
        })
    }
}

#[cfg(test)]
mod tests;
