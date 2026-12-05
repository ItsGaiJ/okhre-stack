// SPDX-License-Identifier: GPL-3.0-or-later

//! The FastCGI dispatcher of one PHP version. It listens on the version's
//! first port and hands each connection to an idle php-cgi member, starting
//! more while all are busy (up to `max`) and stopping extra ones once they
//! have been idle for `idle` seconds (down to `min`).
//!
//! It works at the connection level and never reads FastCGI: nginx opens one
//! connection per request (`fastcgi_keep_conn` is off) and php-cgi closes it
//! after the response, so a connection is a request and a member serves one
//! at a time.

use std::collections::{HashSet, VecDeque};
use std::future::Future;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use ochre_core::config::PhpPool;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, watch};
use tokio::task::{AbortHandle, JoinHandle};
use tokio::time::Instant;

use crate::error::AgentError;
use crate::events::{ServiceState, Snapshot};

/// nginx's `fastcgi_read_timeout`: a connection waits this long for a member.
pub const QUEUE_TIMEOUT: Duration = Duration::from_secs(30);
const REAP_INTERVAL: Duration = Duration::from_secs(1);
const RECHECK_INTERVAL: Duration = Duration::from_millis(250);
const RECHECK_TIMEOUT: Duration = Duration::from_millis(200);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const SETTLE_POLL: Duration = Duration::from_millis(20);

/// What the dispatcher needs from a php-cgi member: the agent's service, or
/// a fake in tests.
pub trait Member: Clone + Send + Sync + 'static {
    fn name(&self) -> &str;
    fn port(&self) -> u16;
    fn snapshot(&self) -> Snapshot;
    fn state(&self) -> ServiceState;
    fn watch(&self) -> watch::Receiver<Snapshot>;
    /// False when the start was refused.
    fn start(&self) -> impl Future<Output = bool> + Send;
    /// Returns once the member is stopped.
    fn stop(&self) -> impl Future<Output = ()> + Send;
    fn set_used_by(&self, projects: Vec<String>) -> impl Future<Output = ()> + Send;
}

/// Makes the members of a version.
pub trait Factory: Clone + Send + Sync + 'static {
    type Member: Member;
    /// A stopped member for `instance`, on a port not in `taken`.
    fn create(
        &self,
        pool: &PhpPool,
        instance: u8,
        taken: HashSet<u16>,
    ) -> impl Future<Output = anyhow::Result<Self::Member>> + Send;
    /// The member runs with `pool`'s settings from its next start.
    fn respec(
        &self,
        member: &Self::Member,
        pool: &PhpPool,
        instance: u8,
    ) -> impl Future<Output = ()> + Send;
    /// The member is gone for good.
    fn removed(&self, member: &Self::Member);
}

pub struct Dispatcher<F: Factory> {
    shared: Arc<Shared<F>>,
}

impl<F: Factory> Clone for Dispatcher<F> {
    fn clone(&self) -> Self {
        Dispatcher {
            shared: Arc::clone(&self.shared),
        }
    }
}

struct Shared<F: Factory> {
    group: String,
    factory: F,
    inner: Mutex<Inner<F::Member>>,
}

struct Inner<M> {
    pool: PhpPool,
    port: u16,
    /// The accept loop, while the version runs.
    accepting: Option<JoinHandle<()>>,
    reaper: Option<AbortHandle>,
    /// Instance `n` at index `n - 1`; those above `max` are being retired.
    seats: Vec<Seat<M>>,
    /// Connections waiting for a member, oldest first.
    queue: VecDeque<oneshot::Sender<u8>>,
    used_by: Vec<String>,
}

struct Seat<M> {
    instance: u8,
    member: M,
    /// Serving a connection, or being stopped or started again.
    busy: bool,
    idle_since: Instant,
    /// Started by the dispatcher and not yet running.
    starting: bool,
    /// What to do once its connection ends.
    retire: Option<Retire>,
    /// A connect to it failed: no connection is handed to it until it
    /// accepts one again.
    suspect: bool,
    /// Runs with settings it was given before the current ones.
    stale: bool,
    /// Connections it served since it last started, for `max_requests`.
    served: u32,
    /// Being stopped for good: no longer counted against `min` and `max`.
    leaving: bool,
    watcher: AbortHandle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Retire {
    Stop,
    /// Stop and start again, with the settings it was given since.
    Respawn,
}

enum Acquired<F: Factory> {
    Lease(Lease<F>),
    TimedOut,
    Closed,
}

/// A member handed to one connection; given back when dropped.
struct Lease<F: Factory> {
    shared: Arc<Shared<F>>,
    instance: u8,
    port: u16,
    failed: bool,
}

impl<F: Factory> Drop for Lease<F> {
    fn drop(&mut self) {
        if self.failed {
            self.shared.unreachable(self.instance);
        } else {
            self.shared.release(self.instance);
        }
    }
}

fn is_down(state: ServiceState) -> bool {
    matches!(state, ServiceState::Stopped | ServiceState::Failed)
}

impl<F: Factory> Dispatcher<F> {
    /// Creates the members, stopped; `port` is where it will listen (0: any).
    pub async fn new(factory: F, pool: PhpPool, port: u16) -> anyhow::Result<Self> {
        let shared = Arc::new(Shared {
            group: pool.slot.php_group(),
            factory,
            inner: Mutex::new(Inner {
                pool: pool.clone(),
                port,
                accepting: None,
                reaper: None,
                seats: Vec::new(),
                queue: VecDeque::new(),
                used_by: Vec::new(),
            }),
        });
        let dispatcher = Dispatcher { shared };
        dispatcher.grow(&pool).await?;
        Ok(dispatcher)
    }

    pub fn group(&self) -> &str {
        &self.shared.group
    }

    pub fn port(&self) -> u16 {
        self.shared.lock().port
    }

    /// The dispatcher's port and every member's.
    pub fn ports(&self) -> Vec<u16> {
        let inner = self.shared.lock();
        std::iter::once(inner.port)
            .chain(inner.seats.iter().map(|seat| seat.member.port()))
            .collect()
    }

    pub fn is_running(&self) -> bool {
        self.shared.lock().accepting.is_some()
    }

    /// Creates the members up to `max` that do not exist yet, at once.
    async fn grow(&self, pool: &PhpPool) -> anyhow::Result<()> {
        let (next, taken, used_by) = {
            let inner = self.shared.lock();
            let taken: HashSet<u16> = std::iter::once(inner.port)
                .chain(inner.seats.iter().map(|seat| seat.member.port()))
                .collect();
            (inner.seats.len() + 1, taken, inner.used_by.clone())
        };
        let mut creating = tokio::task::JoinSet::new();
        for instance in next..=usize::from(pool.max) {
            let instance = u8::try_from(instance)?;
            let (factory, pool, taken) = (self.shared.factory.clone(), pool.clone(), taken.clone());
            creating.spawn(async move { (instance, factory.create(&pool, instance, taken).await) });
        }
        let mut created = Vec::new();
        while let Some(joined) = creating.join_next().await {
            let (instance, member) = joined?;
            created.push((instance, member?));
        }
        created.sort_by_key(|(instance, _)| *instance);
        for (instance, member) in created {
            member.set_used_by(used_by.clone()).await;
            let watcher = watch_member(Arc::downgrade(&self.shared), instance, member.watch());
            self.shared.lock().seats.push(Seat {
                instance,
                member,
                busy: false,
                idle_since: Instant::now(),
                starting: false,
                retire: None,
                suspect: false,
                stale: false,
                served: 0,
                leaving: false,
                watcher,
            });
        }
        Ok(())
    }

    /// Listens and starts `min` members; returns the members it started.
    pub async fn start(&self) -> anyhow::Result<Vec<String>> {
        let port = {
            let inner = self.shared.lock();
            if inner.accepting.is_some() {
                return Ok(Vec::new());
            }
            inner.port
        };
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .await
            .map_err(|_| AgentError::PortUnavailable {
                service: self.shared.group.clone(),
                tried: vec![port],
            })?;
        let port = listener.local_addr()?.port();
        let weak = Arc::downgrade(&self.shared);
        let accepting = tokio::spawn(accept_loop(weak.clone(), listener));
        let reaper = tokio::spawn(reap(weak)).abort_handle();
        let mut inner = self.shared.lock();
        inner.port = port;
        inner.accepting = Some(accepting);
        inner.reaper = Some(reaper);
        let before: HashSet<u8> = starting(&inner);
        self.shared.fill(&mut inner);
        let started = inner
            .seats
            .iter()
            .filter(|seat| seat.starting && !before.contains(&seat.instance))
            .map(|seat| seat.member.name().to_owned())
            .collect();
        tracing::info!(group = %self.shared.group, port, "dispatcher listening");
        Ok(started)
    }

    /// Stops listening, drops the waiting connections and stops every member.
    /// Returns the members' names. The port is free once it returns.
    pub async fn stop(&self) -> Vec<String> {
        let (accepting, members): (_, Vec<F::Member>) = {
            let mut inner = self.shared.lock();
            let accepting = inner.accepting.take();
            if let Some(accepting) = &accepting {
                accepting.abort();
            }
            if let Some(reaper) = inner.reaper.take() {
                reaper.abort();
            }
            inner.queue.clear();
            for seat in &mut inner.seats {
                seat.starting = false;
                seat.retire = None;
            }
            let members = inner.seats.iter().map(|seat| seat.member.clone()).collect();
            (accepting, members)
        };
        if let Some(accepting) = accepting {
            // abort() only asks: the listener is dropped when the task ends.
            let _ = accepting.await;
            tracing::info!(group = %self.shared.group, "dispatcher stopped");
        }
        for member in &members {
            member.stop().await;
        }
        let mut inner = self.shared.lock();
        self.shared.trim(&mut inner);
        members
            .iter()
            .map(|member| member.name().to_owned())
            .collect()
    }

    /// Stops everything and forgets the members.
    pub async fn close(&self) -> Vec<String> {
        let names = self.stop().await;
        let seats = std::mem::take(&mut self.shared.lock().seats);
        for seat in seats {
            seat.watcher.abort();
            self.shared.factory.removed(&seat.member);
        }
        names
    }

    /// Takes new settings without stopping what serves: members above `max`
    /// and, when the build or Xdebug changed, every member are retired once
    /// their current connection ends.
    pub async fn configure(&self, pool: PhpPool) -> anyhow::Result<()> {
        let respec = {
            let mut inner = self.shared.lock();
            let old = std::mem::replace(&mut inner.pool, pool.clone());
            old.path != pool.path || old.xdebug != pool.xdebug
        };
        self.grow(&pool).await?;
        if respec {
            let members: Vec<(u8, F::Member)> = self
                .shared
                .lock()
                .seats
                .iter()
                .map(|seat| (seat.instance, seat.member.clone()))
                .collect();
            for (instance, member) in &members {
                self.shared.factory.respec(member, &pool, *instance).await;
            }
        }
        let mut inner = self.shared.lock();
        let max = inner.pool.max;
        for index in 0..inner.seats.len() {
            let seat = &mut inner.seats[index];
            let instance = seat.instance;
            let wanted = if instance > max {
                Some(Retire::Stop)
            } else if respec && !is_down(seat.member.state()) {
                Some(Retire::Respawn)
            } else {
                None
            };
            if wanted == Some(Retire::Respawn) {
                seat.stale = true;
            }
            if seat.retire == Some(Retire::Stop) && wanted.is_none() {
                seat.retire = None;
            }
            let Some(retire) = wanted else {
                continue;
            };
            if instance > max && is_down(seat.member.state()) && !seat.busy {
                continue;
            }
            if seat.busy || seat.starting {
                seat.retire = Some(retire);
            } else {
                seat.busy = true;
                seat.leaving = retire == Retire::Stop;
                let member = seat.member.clone();
                self.shared.retire(instance, member, retire);
            }
        }
        self.shared.fill(&mut inner);
        self.shared.trim(&mut inner);
        Ok(())
    }

    /// Waits until `min` members run with the current settings and none runs
    /// with older ones, or `timeout` passes.
    pub async fn settle(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let stale = {
                let inner = self.shared.lock();
                inner.seats[..inner.active()].iter().any(|seat| seat.stale)
            };
            if !stale && self.failure().is_none() {
                return;
            }
            tokio::time::sleep(SETTLE_POLL).await;
        }
    }

    /// None when it listens and at least `min` members run with the current
    /// settings; else the first of the first `min` members that does not, or
    /// the group.
    pub fn failure(&self) -> Option<String> {
        let inner = self.shared.lock();
        if inner.accepting.is_none() {
            return Some(self.shared.group.clone());
        }
        let min = usize::from(inner.pool.min);
        let running = inner
            .seats
            .iter()
            .take(usize::from(inner.pool.max))
            .filter(|seat| seat.member.state() == ServiceState::Running && !seat.stale)
            .count();
        if running >= min {
            return None;
        }
        Some(
            inner
                .seats
                .iter()
                .take(min)
                .find(|seat| seat.member.state() != ServiceState::Running || seat.stale)
                .map_or_else(
                    || self.shared.group.clone(),
                    |seat| seat.member.name().to_owned(),
                ),
        )
    }

    /// The first `min` members, and the others while they are not stopped.
    pub fn status(&self) -> Vec<Snapshot> {
        let inner = self.shared.lock();
        let queued = inner
            .queue
            .iter()
            .filter(|waiter| !waiter.is_closed())
            .count();
        inner
            .seats
            .iter()
            .filter_map(|seat| {
                let mut snapshot = seat.member.snapshot();
                let shown = seat.instance <= inner.pool.min
                    || seat.starting
                    || snapshot.state != ServiceState::Stopped;
                if !shown {
                    return None;
                }
                snapshot.busy = seat.busy && snapshot.state == ServiceState::Running;
                snapshot.queued = u32::try_from(queued).unwrap_or(u32::MAX);
                Some(snapshot)
            })
            .collect()
    }

    pub fn member(&self, name: &str) -> Option<F::Member> {
        self.shared
            .lock()
            .seats
            .iter()
            .find(|seat| seat.member.name() == name)
            .map(|seat| seat.member.clone())
    }

    pub async fn set_used_by(&self, projects: Vec<String>) {
        let members: Vec<F::Member> = {
            let mut inner = self.shared.lock();
            if inner.used_by == projects {
                return;
            }
            inner.used_by.clone_from(&projects);
            inner.seats.iter().map(|seat| seat.member.clone()).collect()
        };
        for member in members {
            member.set_used_by(projects.clone()).await;
        }
    }
}

/// The instances being started.
fn starting<M>(inner: &Inner<M>) -> HashSet<u8> {
    inner
        .seats
        .iter()
        .filter(|seat| seat.starting)
        .map(|seat| seat.instance)
        .collect()
}

impl<M: Member> Inner<M> {
    fn index(&self, instance: u8) -> Option<usize> {
        self.seats.iter().position(|seat| seat.instance == instance)
    }

    /// The seats within `max`.
    fn active(&self) -> usize {
        usize::from(self.pool.max).min(self.seats.len())
    }

    /// Members within `max` that run or will: counted against `min` and `max`.
    fn live(&self) -> usize {
        self.seats[..self.active()]
            .iter()
            .filter(|seat| {
                !seat.leaving && (seat.starting || seat.busy || !is_down(seat.member.state()))
            })
            .count()
    }

    /// An idle running member, marked busy.
    fn take(&mut self) -> Option<(u8, u16)> {
        let active = self.active();
        let seat = self.seats[..active].iter_mut().find(|seat| {
            !seat.busy
                && !seat.suspect
                && seat.retire.is_none()
                && seat.member.state() == ServiceState::Running
        })?;
        seat.busy = true;
        Some((seat.instance, seat.member.port()))
    }
}

impl<F: Factory> Shared<F> {
    fn lock(&self) -> MutexGuard<'_, Inner<F::Member>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn acquire(self: &Arc<Self>, deadline: Instant) -> Acquired<F> {
        let mut waiting = {
            let mut inner = self.lock();
            if inner.accepting.is_none() {
                return Acquired::Closed;
            }
            if let Some((instance, port)) = inner.take() {
                return Acquired::Lease(self.lease(instance, port));
            }
            let (tx, rx) = oneshot::channel();
            inner.queue.push_back(tx);
            self.fill(&mut inner);
            rx
        };
        let instance = match tokio::time::timeout_at(deadline, &mut waiting).await {
            Ok(Ok(instance)) => instance,
            Ok(Err(_)) => return Acquired::Closed,
            Err(_) => {
                // A member may have been handed over just as the time ran out.
                waiting.close();
                match waiting.try_recv() {
                    Ok(instance) => instance,
                    Err(_) => {
                        self.lock().queue.retain(|waiter| !waiter.is_closed());
                        return Acquired::TimedOut;
                    }
                }
            }
        };
        let port = {
            let inner = self.lock();
            inner
                .index(instance)
                .map(|index| inner.seats[index].member.port())
        };
        match port {
            Some(port) => Acquired::Lease(self.lease(instance, port)),
            None => Acquired::Closed,
        }
    }

    fn lease(self: &Arc<Self>, instance: u8, port: u16) -> Lease<F> {
        Lease {
            shared: Arc::clone(self),
            instance,
            port,
            failed: false,
        }
    }

    /// A member is free: it is retired if it was asked to be, else handed to
    /// the oldest waiting connection, else left idle.
    fn offer(self: &Arc<Self>, inner: &mut Inner<F::Member>, instance: u8) {
        let Some(index) = inner.index(instance) else {
            return;
        };
        let max = inner.pool.max;
        let seat = &mut inner.seats[index];
        if seat.busy {
            return;
        }
        let state = seat.member.state();
        let retire = seat
            .retire
            .take()
            .or((instance > max).then_some(Retire::Stop));
        if let Some(retire) = retire {
            if retire == Retire::Stop && is_down(state) {
                return;
            }
            seat.busy = true;
            seat.leaving = retire == Retire::Stop;
            let member = seat.member.clone();
            self.retire(instance, member, retire);
            return;
        }
        if seat.suspect || state != ServiceState::Running {
            return;
        }
        while let Some(waiter) = inner.queue.pop_front() {
            if waiter.send(instance).is_ok() {
                inner.seats[index].busy = true;
                return;
            }
        }
        inner.seats[index].idle_since = Instant::now();
    }

    /// Stops the member (already marked busy), and starts it again for a
    /// `Respawn` while the version runs.
    fn retire(self: &Arc<Self>, instance: u8, member: F::Member, retire: Retire) {
        let shared = Arc::clone(self);
        tokio::spawn(async move {
            member.stop().await;
            let respawn = {
                let mut inner = shared.lock();
                let respawn = retire == Retire::Respawn
                    && instance <= inner.pool.max
                    && inner.accepting.is_some();
                if let Some(index) = inner.index(instance) {
                    inner.seats[index].busy = false;
                    inner.seats[index].leaving = false;
                    inner.seats[index].starting = respawn;
                }
                if !respawn {
                    shared.trim(&mut inner);
                    shared.fill(&mut inner);
                }
                respawn
            };
            if respawn {
                shared.start_member(instance, member).await;
            }
        });
    }

    async fn start_member(self: &Arc<Self>, instance: u8, member: F::Member) {
        if !member.start().await {
            let mut inner = self.lock();
            if let Some(index) = inner.index(instance) {
                inner.seats[index].starting = false;
            }
        }
    }

    /// Starts stopped members while connections wait for more than are
    /// starting, or fewer than `min` run; never more than `max`.
    fn fill(self: &Arc<Self>, inner: &mut Inner<F::Member>) {
        if inner.accepting.is_none() {
            return;
        }
        let active = inner.active();
        let min = usize::from(inner.pool.min);
        let waiting = inner
            .queue
            .iter()
            .filter(|waiter| !waiter.is_closed())
            .count();
        let mut starting = inner.seats[..active]
            .iter()
            .filter(|seat| seat.starting)
            .count();
        let mut live = inner.live();
        for seat in &mut inner.seats[..active] {
            if live >= active || (starting >= waiting && live >= min) {
                break;
            }
            if seat.busy || seat.starting || !is_down(seat.member.state()) {
                continue;
            }
            seat.starting = true;
            starting += 1;
            live += 1;
            let shared = Arc::clone(self);
            let (instance, member) = (seat.instance, seat.member.clone());
            tokio::spawn(async move { shared.start_member(instance, member).await });
        }
    }

    /// Forgets the stopped members above `max`.
    fn trim(&self, inner: &mut Inner<F::Member>) {
        while let Some(last) = inner.seats.last() {
            if last.instance <= inner.pool.max || last.busy || !is_down(last.member.state()) {
                return;
            }
            if let Some(seat) = inner.seats.pop() {
                seat.watcher.abort();
                self.factory.removed(&seat.member);
            }
        }
    }

    fn release(self: &Arc<Self>, instance: u8) {
        let mut inner = self.lock();
        let limit = inner.pool.max_requests;
        if let Some(index) = inner.index(instance) {
            let seat = &mut inner.seats[index];
            seat.busy = false;
            seat.served += 1;
            if limit > 0 && seat.served >= limit && seat.retire.is_none() {
                tracing::info!(service = %seat.member.name(), "request limit; replacing");
                seat.retire = Some(Retire::Respawn);
            }
        }
        self.offer(&mut inner, instance);
        self.trim(&mut inner);
        self.fill(&mut inner);
    }

    /// A connect to the member failed: it gets no connection until it
    /// accepts one again or runs anew.
    fn unreachable(self: &Arc<Self>, instance: u8) {
        let mut inner = self.lock();
        let Some(index) = inner.index(instance) else {
            return;
        };
        let seat = &mut inner.seats[index];
        seat.busy = false;
        seat.suspect = true;
        tokio::spawn(recheck(Arc::downgrade(self), instance, seat.member.port()));
        self.fill(&mut inner);
    }

    fn on_state(self: &Arc<Self>, instance: u8, state: ServiceState) {
        let mut inner = self.lock();
        let Some(index) = inner.index(instance) else {
            return;
        };
        match state {
            ServiceState::Running => {
                let seat = &mut inner.seats[index];
                // A change since: its own notice follows.
                if seat.member.state() != ServiceState::Running {
                    return;
                }
                seat.starting = false;
                seat.suspect = false;
                // A member being retired, or due to be, runs the old settings:
                // this is a late notice of its last start. Its stop clears
                // the mark.
                if !seat.busy && seat.retire.is_none() {
                    seat.stale = false;
                }
                seat.served = 0;
                seat.idle_since = Instant::now();
                self.offer(&mut inner, instance);
            }
            ServiceState::Stopped | ServiceState::Failed => {
                inner.seats[index].starting = false;
                inner.seats[index].stale = false;
                self.trim(&mut inner);
                self.fill(&mut inner);
            }
            ServiceState::Starting | ServiceState::Backoff | ServiceState::Stopping => {}
        }
    }

    /// Stops the members above `min` idle for longer than `idle` while more
    /// than `min` run, highest first, and starts members to keep `min`.
    fn reap(self: &Arc<Self>, inner: &mut Inner<F::Member>) {
        let min = usize::from(inner.pool.min);
        let idle = Duration::from_secs(u64::from(inner.pool.idle));
        let mut live = inner.live();
        let active = inner.active();
        for index in (min..active).rev() {
            if live <= min {
                break;
            }
            let seat = &mut inner.seats[index];
            if seat.busy
                || seat.starting
                || seat.retire.is_some()
                || seat.member.state() != ServiceState::Running
                || seat.idle_since.elapsed() < idle
            {
                continue;
            }
            seat.busy = true;
            seat.leaving = true;
            live -= 1;
            tracing::info!(service = %seat.member.name(), "idle; stopping");
            let (instance, member) = (seat.instance, seat.member.clone());
            self.retire(instance, member, Retire::Stop);
        }
        self.fill(inner);
    }
}

/// Feeds a member's state changes to the dispatcher.
fn watch_member<F: Factory>(
    shared: Weak<Shared<F>>,
    instance: u8,
    mut status: watch::Receiver<Snapshot>,
) -> AbortHandle {
    tokio::spawn(async move {
        let mut last = status.borrow_and_update().state;
        while status.changed().await.is_ok() {
            let state = status.borrow_and_update().state;
            if state == last {
                continue;
            }
            last = state;
            let Some(shared) = shared.upgrade() else {
                return;
            };
            shared.on_state(instance, state);
        }
    })
    .abort_handle()
}

async fn accept_loop<F: Factory>(shared: Weak<Shared<F>>, listener: TcpListener) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let Some(shared) = shared.upgrade() else {
                    return;
                };
                tokio::spawn(serve(shared, stream));
            }
            Err(err) => {
                tracing::warn!(%err, "dispatcher cannot accept");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

async fn reap<F: Factory>(shared: Weak<Shared<F>>) {
    let mut tick = tokio::time::interval(REAP_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let Some(shared) = shared.upgrade() else {
            return;
        };
        let mut inner = shared.lock();
        shared.reap(&mut inner);
    }
}

/// Gives a member that refused a connection back once it accepts one.
async fn recheck<F: Factory>(shared: Weak<Shared<F>>, instance: u8, port: u16) {
    loop {
        tokio::time::sleep(RECHECK_INTERVAL).await;
        let Some(strong) = shared.upgrade() else {
            return;
        };
        {
            let inner = strong.lock();
            let Some(index) = inner.index(instance) else {
                return;
            };
            let seat = &inner.seats[index];
            // Not running: its next start clears the mark.
            if !seat.suspect || seat.member.state() != ServiceState::Running {
                return;
            }
        }
        if crate::ports::probe(port, RECHECK_TIMEOUT).await.is_ok() {
            let mut inner = strong.lock();
            if let Some(index) = inner.index(instance) {
                inner.seats[index].suspect = false;
            }
            strong.offer(&mut inner, instance);
            return;
        }
    }
}

/// One request: waits for a member, then copies both ways until either side
/// closes. A member that refuses the connection is skipped, once.
async fn serve<F: Factory>(shared: Arc<Shared<F>>, mut client: TcpStream) {
    let _ = client.set_nodelay(true);
    let deadline = Instant::now() + QUEUE_TIMEOUT;
    for _ in 0..2 {
        let mut lease = match shared.acquire(deadline).await {
            Acquired::Lease(lease) => lease,
            Acquired::TimedOut => {
                let slot = shared.lock().pool.slot;
                tracing::warn!(%slot, "dispatcher_queue_timeout");
                return;
            }
            Acquired::Closed => return,
        };
        let connect = TcpStream::connect((Ipv4Addr::LOCALHOST, lease.port));
        match tokio::time::timeout(CONNECT_TIMEOUT, connect).await {
            Ok(Ok(mut member)) => {
                let _ = member.set_nodelay(true);
                let _ = tokio::io::copy_bidirectional(&mut client, &mut member).await;
                return;
            }
            outcome => {
                let err = match outcome {
                    Ok(Err(err)) => err,
                    _ => std::io::ErrorKind::TimedOut.into(),
                };
                tracing::warn!(group = %shared.group, port = lease.port, %err, "member refused a connection");
                lease.failed = true;
            }
        }
    }
}

#[cfg(test)]
mod tests;
