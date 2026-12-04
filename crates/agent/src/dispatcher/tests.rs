// SPDX-License-Identifier: GPL-3.0-or-later

//! The dispatcher against fake members: TCP servers in the test process that
//! serve one connection at a time, as php-cgi does.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, AtomicU32, Ordering};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use super::*;

#[derive(Default)]
struct Behaviour {
    /// How long a request takes.
    delay_ms: AtomicU32,
    /// Where a `self` request calls back.
    dispatcher_port: AtomicU16,
}

#[derive(Clone)]
struct Fake(Arc<FakeInner>);

struct FakeInner {
    name: String,
    port: u16,
    behaviour: Arc<Behaviour>,
    status: watch::Sender<Snapshot>,
    server: Mutex<Option<AbortHandle>>,
    starts: AtomicU32,
}

fn snapshot(name: &str, port: u16, state: ServiceState) -> Snapshot {
    Snapshot {
        service: name.to_owned(),
        group: Some("php84".to_owned()),
        state,
        pid: None,
        port,
        restarts: 0,
        since: String::new(),
        error: None,
        warnings: Vec::new(),
        used_by: Vec::new(),
        busy: false,
        queued: 0,
        run: false,
        second_port: None,
    }
}

impl Fake {
    fn set_state(&self, state: ServiceState) {
        self.0.status.send_modify(|snapshot| snapshot.state = state);
    }

    fn halt_server(&self) {
        if let Some(server) = self.0.server.lock().unwrap().take() {
            server.abort();
        }
    }

    /// Closes its port but still says it runs.
    fn break_listener(&self) {
        self.halt_server();
    }
}

impl Member for Fake {
    fn name(&self) -> &str {
        &self.0.name
    }

    fn port(&self) -> u16 {
        self.0.port
    }

    fn snapshot(&self) -> Snapshot {
        self.0.status.borrow().clone()
    }

    fn state(&self) -> ServiceState {
        self.0.status.borrow().state
    }

    fn watch(&self) -> watch::Receiver<Snapshot> {
        self.0.status.subscribe()
    }

    async fn start(&self) -> bool {
        if !is_down(self.state()) {
            return true;
        }
        self.set_state(ServiceState::Starting);
        // The listener of an aborted server is dropped a moment later.
        let mut tries = 0;
        let listener = loop {
            match std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, self.0.port)) {
                Ok(listener) => break listener,
                Err(err) if tries == 50 => panic!("cannot bind {}: {err}", self.0.port),
                Err(_) => {
                    tries += 1;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        };
        listener.set_nonblocking(true).unwrap();
        let listener = TcpListener::from_std(listener).unwrap();
        let server = tokio::spawn(serve_requests(self.clone(), listener)).abort_handle();
        *self.0.server.lock().unwrap() = Some(server);
        self.0.starts.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(20)).await;
        self.set_state(ServiceState::Running);
        true
    }

    async fn stop(&self) {
        self.halt_server();
        self.set_state(ServiceState::Stopped);
    }

    async fn set_used_by(&self, _projects: Vec<String>) {}
}

/// One request at a time: `hello` answers the member's name after the delay;
/// `self` first makes a `hello` request through the dispatcher.
async fn serve_requests(fake: Fake, listener: TcpListener) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        let mut stream = BufReader::new(stream);
        let mut line = String::new();
        if stream.read_line(&mut line).await.unwrap_or(0) == 0 {
            continue;
        }
        let mut answer = String::new();
        if line.trim() == "self" {
            let port = fake.0.behaviour.dispatcher_port.load(Ordering::SeqCst);
            answer = request(port, "hello").await;
            answer.push(' ');
        }
        let delay = fake.0.behaviour.delay_ms.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(u64::from(delay))).await;
        answer.push_str(&fake.0.name);
        let _ = stream.get_mut().write_all(answer.as_bytes()).await;
    }
}

#[derive(Default)]
struct Fakes {
    behaviour: Arc<Behaviour>,
    created: Mutex<Vec<Fake>>,
    removed: Mutex<Vec<String>>,
}

impl Factory for Arc<Fakes> {
    type Member = Fake;

    async fn create(
        &self,
        pool: &PhpPool,
        instance: u8,
        _taken: HashSet<u16>,
    ) -> anyhow::Result<Fake> {
        let port = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
            .local_addr()?
            .port();
        let name = format!("{}-{instance}", pool.slot.php_group());
        let (status, _) = watch::channel(snapshot(&name, port, ServiceState::Stopped));
        let fake = Fake(Arc::new(FakeInner {
            name,
            port,
            behaviour: Arc::clone(&self.behaviour),
            status,
            server: Mutex::new(None),
            starts: AtomicU32::new(0),
        }));
        self.created.lock().unwrap().push(fake.clone());
        Ok(fake)
    }

    async fn respec(&self, _member: &Fake, _pool: &PhpPool, _instance: u8) {}

    fn removed(&self, member: &Fake) {
        self.removed.lock().unwrap().push(member.0.name.clone());
    }
}

impl Fakes {
    /// In instance order: they are created at once.
    fn all(&self) -> Vec<Fake> {
        let mut all = self.created.lock().unwrap().clone();
        all.sort_by(|a, b| a.0.name.cmp(&b.0.name));
        all
    }

    fn fake(&self, instance: usize) -> Fake {
        self.all()[instance - 1].clone()
    }

    fn starts(&self) -> Vec<u32> {
        self.all()
            .iter()
            .map(|fake| fake.0.starts.load(Ordering::SeqCst))
            .collect()
    }
}

fn pool(min: u8, max: u8, idle: u32) -> PhpPool {
    PhpPool {
        slot: "8.4".parse().unwrap(),
        path: PathBuf::from("bin/php/8.4.28"),
        min,
        max,
        idle,
        max_requests: 0,
        xdebug: None,
    }
}

async fn request(port: u16, kind: &str) -> String {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .await
        .unwrap();
    stream
        .write_all(format!("{kind}\n").as_bytes())
        .await
        .unwrap();
    let mut answer = String::new();
    let _ = stream.read_to_string(&mut answer).await;
    answer
}

async fn started(
    min: u8,
    max: u8,
    idle: u32,
    delay_ms: u32,
) -> (Arc<Fakes>, Dispatcher<Arc<Fakes>>) {
    let fakes = Arc::new(Fakes::default());
    fakes.behaviour.delay_ms.store(delay_ms, Ordering::SeqCst);
    let dispatcher = Dispatcher::new(Arc::clone(&fakes), pool(min, max, idle), 0)
        .await
        .unwrap();
    dispatcher.start().await.unwrap();
    fakes
        .behaviour
        .dispatcher_port
        .store(dispatcher.port(), Ordering::SeqCst);
    dispatcher.settle(Duration::from_secs(2)).await;
    (fakes, dispatcher)
}

/// `n` requests at once; their answers.
async fn burst(port: u16, kind: &'static str, n: usize) -> Vec<String> {
    let tasks: Vec<_> = (0..n).map(|_| tokio::spawn(request(port, kind))).collect();
    let mut answers = Vec::new();
    for task in tasks {
        answers.push(task.await.unwrap());
    }
    answers
}

fn running(dispatcher: &Dispatcher<Arc<Fakes>>) -> usize {
    dispatcher
        .status()
        .iter()
        .filter(|status| status.state == ServiceState::Running)
        .count()
}

#[tokio::test(flavor = "multi_thread")]
async fn starts_min_members_and_creates_max() {
    let (fakes, dispatcher) = started(2, 4, 300, 0).await;
    assert_eq!(fakes.starts(), [1, 1, 0, 0]);
    assert_eq!(dispatcher.failure(), None);
    let shown: Vec<String> = dispatcher.status().into_iter().map(|s| s.service).collect();
    assert_eq!(
        shown,
        ["php84-1", "php84-2"],
        "stopped extra members are not shown"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn busy_members_queue_the_rest_and_more_start_up_to_max() {
    let (fakes, dispatcher) = started(1, 2, 300, 300).await;
    let begun = Instant::now();
    let answers = burst(dispatcher.port(), "hello", 4).await;
    let took = begun.elapsed();
    assert!(
        answers.iter().all(|answer| answer.starts_with("php84-")),
        "{answers:?}"
    );
    let distinct: HashSet<&String> = answers.iter().collect();
    assert_eq!(distinct.len(), 2, "{answers:?}");
    assert_eq!(fakes.starts(), [1, 1]);
    assert!(
        took >= Duration::from_millis(550),
        "two rounds of two: {took:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn self_calls_succeed_up_to_max_minus_one() {
    let (_fakes, dispatcher) = started(1, 4, 300, 50).await;
    let answers = burst(dispatcher.port(), "self", 3).await;
    for answer in &answers {
        let names: Vec<&str> = answer.split(' ').collect();
        assert_eq!(names.len(), 2, "{answers:?}");
        assert_ne!(names[0], names[1], "the inner call ran on another member");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn extra_members_stop_after_the_idle_timeout() {
    let (fakes, dispatcher) = started(1, 3, 1, 200).await;
    burst(dispatcher.port(), "hello", 3).await;
    assert_eq!(fakes.starts(), [1, 1, 1]);
    assert_eq!(running(&dispatcher), 3);
    tokio::time::sleep(Duration::from_millis(3000)).await;
    assert_eq!(running(&dispatcher), 1, "{:?}", dispatcher.status());
    assert_eq!(
        fakes.fake(1).state(),
        ServiceState::Running,
        "the lowest is kept"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn new_settings_retire_a_member_after_its_connection() {
    let (fakes, dispatcher) = started(1, 1, 300, 600).await;
    let port = dispatcher.port();
    let long = tokio::spawn(request(port, "hello"));
    tokio::time::sleep(Duration::from_millis(150)).await;
    let mut changed = pool(1, 1, 300);
    changed.path = PathBuf::from("bin/php/8.4.29");
    dispatcher.configure(changed).await.unwrap();
    assert_eq!(
        long.await.unwrap(),
        "php84-1",
        "the request in flight completes"
    );
    dispatcher.settle(Duration::from_secs(2)).await;
    assert_eq!(fakes.starts(), [2], "started again after the request");
    assert_eq!(request(port, "hello").await, "php84-1");
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_xdebug_on_or_off_restarts_the_members() {
    let (fakes, dispatcher) = started(1, 1, 300, 0).await;
    let mut on = pool(1, 1, 300);
    on.xdebug = Some(PathBuf::from(
        "bin/pecl/xdebug/3.5.3-8.4-vs17/php_xdebug.dll",
    ));
    dispatcher.configure(on.clone()).await.unwrap();
    dispatcher.settle(Duration::from_secs(2)).await;
    assert_eq!(fakes.starts(), [2], "restarted to load Xdebug");
    dispatcher.configure(on).await.unwrap();
    dispatcher.settle(Duration::from_secs(2)).await;
    assert_eq!(fakes.starts(), [2], "the same settings restart nothing");
    dispatcher.configure(pool(1, 1, 300)).await.unwrap();
    dispatcher.settle(Duration::from_secs(2)).await;
    assert_eq!(fakes.starts(), [3], "restarted without it");
    assert_eq!(request(dispatcher.port(), "hello").await, "php84-1");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_is_replaced_after_max_requests() {
    let (fakes, dispatcher) = started(1, 1, 300, 0).await;
    let mut limited = pool(1, 1, 300);
    limited.max_requests = 3;
    dispatcher.configure(limited).await.unwrap();
    assert_eq!(fakes.starts(), [1], "a new limit restarts nothing");
    for _ in 0..7 {
        assert_eq!(request(dispatcher.port(), "hello").await, "php84-1");
    }
    dispatcher.settle(Duration::from_secs(2)).await;
    assert_eq!(fakes.starts(), [3], "replaced after the 3rd and 6th");
}

#[tokio::test(flavor = "multi_thread")]
async fn lowering_max_retires_the_members_above_it() {
    let (fakes, dispatcher) = started(1, 3, 300, 300).await;
    let port = dispatcher.port();
    let in_flight = tokio::spawn(burst(port, "hello", 3));
    tokio::time::sleep(Duration::from_millis(150)).await;
    dispatcher.configure(pool(1, 1, 300)).await.unwrap();
    let answers = in_flight.await.unwrap();
    assert!(
        answers.iter().all(|answer| answer.starts_with("php84-")),
        "{answers:?}"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut removed = fakes.removed.lock().unwrap().clone();
    removed.sort();
    assert_eq!(removed, ["php84-2", "php84-3"]);
    assert_eq!(running(&dispatcher), 1);
    assert_eq!(request(port, "hello").await, "php84-1");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_refuses_connections_is_skipped() {
    let (fakes, dispatcher) = started(2, 2, 300, 0).await;
    fakes.fake(1).break_listener();
    // The aborted server's listener closes a moment later.
    tokio::time::sleep(Duration::from_millis(100)).await;
    for _ in 0..4 {
        assert_eq!(request(dispatcher.port(), "hello").await, "php84-2");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_closes_the_port_and_waiting_connections() {
    let (fakes, dispatcher) = started(1, 1, 300, 500).await;
    let port = dispatcher.port();
    let busy = tokio::spawn(request(port, "hello"));
    tokio::time::sleep(Duration::from_millis(100)).await;
    let waiting = tokio::spawn(request(port, "hello"));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(dispatcher.status()[0].queued, 1);
    dispatcher.stop().await;
    assert_eq!(waiting.await.unwrap(), "", "closed without an answer");
    // Binding, not connecting: a connect would also reach whatever another
    // test binds on the freed port meanwhile.
    std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .unwrap_or_else(|err| panic!("port {port} is still held after stop: {err}"));
    let _ = busy.await;
    assert_eq!(fakes.fake(1).state(), ServiceState::Stopped);
    assert_eq!(dispatcher.failure().as_deref(), Some("php84"));
}
