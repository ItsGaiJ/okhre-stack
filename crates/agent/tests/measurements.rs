// SPDX-License-Identifier: GPL-3.0-or-later

//! Measurements against a running agent serving `tests/fixtures/www` as the
//! project `spike`. Run one at a time:
//!
//!   $env:OCHRE_ROOT = 'D:\ochre-dev'
//!   cargo test -p ochre-agent --test measurements -- --ignored --nocapture <name>
//!
//! The project's port and PHP version are read from
//! `<OCHRE_ROOT>/etc/projects/spike.toml`; `OCHRE_TEST_URL` overrides the URL.
//! Tests that change the pool put `app.toml` back afterwards.

mod common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ochre_proto::{Call, Outcome, PhpSetPool, ServiceState, ServiceStatus};
use reqwest::StatusCode;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn root() -> PathBuf {
    PathBuf::from(std::env::var("OCHRE_ROOT").expect("set OCHRE_ROOT to reach the running agent"))
}

/// A value of `etc/projects/spike.toml`, quotes removed.
fn spike(key: &str) -> String {
    let file = root().join("etc").join("projects").join("spike.toml");
    let text = std::fs::read_to_string(&file).expect("read etc/projects/spike.toml");
    text.lines()
        .filter_map(|line| line.split_once('='))
        .find(|(name, _)| name.trim() == key)
        .map(|(_, value)| value.trim().trim_matches('"').to_owned())
        .unwrap_or_else(|| panic!("{key} in spike.toml"))
}

fn base_url() -> String {
    std::env::var("OCHRE_TEST_URL")
        .unwrap_or_else(|_| format!("http://127.0.0.1:{}", spike("local_port")))
}

/// The PHP version spike uses, and its group (`8.4`, `php84`).
fn slot() -> (String, String) {
    let slot = spike("php");
    let group = format!("php{}", slot.replace('.', ""));
    (slot, group)
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(45))
        .build()
        .expect("build the HTTP client")
}

struct Reply {
    status: StatusCode,
    body: String,
    took: Duration,
}

async fn get(client: &reqwest::Client, url: &str) -> Reply {
    let started = Instant::now();
    let response = client.get(url).send().await.expect("send the request");
    let status = response.status();
    let body = response.text().await.expect("read the body");
    Reply {
        status,
        body,
        took: started.elapsed(),
    }
}

/// `n` clients each send `rounds` requests one after another.
async fn clients(path: &str, n: usize, rounds: usize) -> Vec<Reply> {
    let client = client();
    let url = format!("{}/{path}", base_url());
    let tasks: Vec<_> = (0..n)
        .map(|_| {
            let (client, url) = (client.clone(), url.clone());
            tokio::spawn(async move {
                let mut replies = Vec::new();
                for _ in 0..rounds {
                    replies.push(get(&client, &url).await);
                }
                replies
            })
        })
        .collect();
    let mut replies = Vec::new();
    for task in tasks {
        replies.extend(task.await.expect("a client task"));
    }
    replies
}

fn failures(replies: &[Reply]) -> Vec<StatusCode> {
    replies
        .iter()
        .filter(|reply| reply.status != StatusCode::OK)
        .map(|reply| reply.status)
        .collect()
}

/// Changes the pool through `php.set_pool`; `restore` puts app.toml back.
struct Pool {
    pipe: common::Client,
    original: String,
}

impl Pool {
    async fn set(min: Option<u8>, max: Option<u8>, idle: Option<u32>) -> Pool {
        let original = std::fs::read_to_string(app_toml()).expect("read app.toml");
        let mut pool = Pool {
            pipe: common::Client::connect("measurements").await,
            original,
        };
        pool.change(min, max, idle).await;
        pool
    }

    async fn change(&mut self, min: Option<u8>, max: Option<u8>, idle: Option<u32>) {
        let call = Call::PhpSetPool(PhpSetPool {
            slot: slot().0,
            min,
            max,
            idle,
            run: None,
        });
        let outcome = self.pipe.call(call).await;
        assert!(matches!(outcome, Outcome::Result(_)), "{outcome:?}");
    }

    async fn status(&mut self) -> Vec<ServiceStatus> {
        match self.pipe.call(Call::StatusList).await {
            Outcome::Result(value) => serde_json::from_value(value).expect("status.list"),
            Outcome::Error(error) => panic!("{error:?}"),
        }
    }

    /// The members of spike's PHP version that run.
    async fn running(&mut self) -> Vec<ServiceStatus> {
        let group = slot().1;
        self.status()
            .await
            .into_iter()
            .filter(|s| s.group.as_deref() == Some(&group) && s.state == ServiceState::Running)
            .collect()
    }

    async fn restore(mut self) {
        std::fs::write(app_toml(), &self.original).expect("restore app.toml");
        let outcome = self.pipe.call(Call::ConfigReload).await;
        assert!(matches!(outcome, Outcome::Result(_)), "{outcome:?}");
    }
}

fn app_toml() -> PathBuf {
    root().join("etc").join("app.toml")
}

/// 30 concurrent `slow.php` with `max = 3` reach exactly 3 members, in about
/// 30 × 2 s / 3 = 20 s.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running agent; changes app.toml and puts it back"]
async fn m1_spread() {
    let pool = Pool::set(Some(1), Some(3), None).await;
    let started = Instant::now();
    let replies = clients("slow.php", 30, 1).await;
    let pids: BTreeSet<&String> = replies.iter().map(|reply| &reply.body).collect();
    eprintln!(
        "m1: pids={pids:?} failed={:?} wall={:.1?}",
        failures(&replies),
        started.elapsed()
    );
    pool.restore().await;
    assert!(failures(&replies).is_empty());
    assert_eq!(pids.len(), 3);
}

/// 1,200 sequential `hello.php`. Run once with `max_requests = 0` and once
/// with `max_requests = 500`; both should be all 200.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running agent"]
async fn m2_request_limit() {
    let started = Instant::now();
    let replies = clients("hello.php", 1, 1200).await;
    let pids: BTreeSet<&String> = replies.iter().map(|reply| &reply.body).collect();
    eprintln!(
        "m2: failures={:?} distinct_pids={} wall={:.1?}",
        failures(&replies),
        pids.len(),
        started.elapsed()
    );
    assert!(failures(&replies).is_empty());
}

/// 100 sequential `selfcall.php`: all 200, none slower than 1 s once the
/// second member runs.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running agent"]
async fn m3_selfcall_sequential() {
    let replies = clients("selfcall.php", 1, 100).await;
    let slowest = replies[1..].iter().map(|reply| reply.took).max().unwrap();
    eprintln!(
        "m3: failures={:?} first={:.3?} slowest after={slowest:.3?}",
        failures(&replies),
        replies[0].took
    );
    assert!(failures(&replies).is_empty());
    assert!(slowest < Duration::from_secs(1));
}

/// With `max = 1` the inner request finds no member: it waits in the
/// dispatcher's queue for 30 s and the outer one fails. A request sent right
/// after succeeds.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running agent; changes app.toml and puts it back"]
async fn m3b_selfcall_one_member_waits_then_recovers() {
    let pool = Pool::set(Some(1), Some(1), None).await;
    let client = client();
    let stuck = get(&client, &format!("{}/selfcall.php", base_url())).await;
    let after = get(&client, &format!("{}/hello.php", base_url())).await;
    eprintln!(
        "m3b: stuck={} took={:.1?}; after={} took={:.3?}",
        stuck.status, stuck.took, after.status, after.took
    );
    pool.restore().await;
    assert_ne!(stuck.status, StatusCode::OK);
    assert!(stuck.took >= Duration::from_secs(29));
    assert_eq!(after.status, StatusCode::OK);
    assert!(after.took < Duration::from_secs(1));
}

/// With the default `max = 8`: k clients loop `selfcall.php`. Up to k = 7
/// none fails; k = 8 can take every member (each self-call holds two), and a
/// request sent right after succeeds.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running agent; changes app.toml and puts it back"]
async fn m4_selfcall_concurrency() {
    let pool = Pool::set(Some(1), Some(8), None).await;
    let mut failed_below_max = Vec::new();
    for k in [1, 2, 3, 7] {
        let started = Instant::now();
        let replies = clients("selfcall.php", k, 5).await;
        let slowest = replies.iter().map(|reply| reply.took).max().unwrap();
        eprintln!(
            "m4: k={k} requests={} failures={:?} slowest={slowest:.2?} wall={:.1?}",
            replies.len(),
            failures(&replies),
            started.elapsed()
        );
        failed_below_max.extend(failures(&replies));
    }
    let started = Instant::now();
    let replies = clients("selfcall.php", 8, 1).await;
    let slowest = replies.iter().map(|reply| reply.took).max().unwrap();
    let after = get(&client(), &format!("{}/hello.php", base_url())).await;
    eprintln!(
        "m4: k=8 requests=8 failures={:?} slowest={slowest:.1?} wall={:.1?}; after={} took={:.3?}",
        failures(&replies),
        started.elapsed(),
        after.status,
        after.took
    );
    pool.restore().await;
    assert!(failed_below_max.is_empty());
    assert_eq!(after.status, StatusCode::OK);
}

/// With `max = 3`: 8 clients loop `slow.php` for 12 s; after 3 s `max` goes
/// to 4. No request may fail and a 4th PID must answer.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running agent; changes app.toml and puts it back"]
async fn m5_reload_under_load() {
    let mut pool = Pool::set(Some(1), Some(3), None).await;
    let client = client();
    let url = format!("{}/slow.php", base_url());
    let deadline = Instant::now() + Duration::from_secs(12);
    let workers: Vec<_> = (0..8)
        .map(|_| {
            let (client, url) = (client.clone(), url.clone());
            tokio::spawn(async move {
                let mut replies = Vec::new();
                while Instant::now() < deadline {
                    replies.push(get(&client, &url).await);
                }
                replies
            })
        })
        .collect();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let started = Instant::now();
    pool.change(None, Some(4), None).await;
    let took = started.elapsed();
    let mut replies = Vec::new();
    for worker in workers {
        replies.extend(worker.await.unwrap());
    }
    let pids: BTreeSet<&String> = replies.iter().map(|reply| &reply.body).collect();
    eprintln!(
        "m5: set_pool took={took:.1?} requests={} pids={pids:?} failures={:?}",
        replies.len(),
        failures(&replies)
    );
    pool.restore().await;
    assert!(failures(&replies).is_empty());
    assert_eq!(pids.len(), 4);
}

/// With `max = 8`: 8 `slow.php` take every member; a 9th request waits and
/// completes once one is free.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running agent; changes app.toml and puts it back"]
async fn m6_ninth_request_waits() {
    let pool = Pool::set(Some(1), Some(8), None).await;
    let busy = tokio::spawn(clients("slow.php", 8, 1));
    tokio::time::sleep(Duration::from_millis(1000)).await;
    let ninth = get(&client(), &format!("{}/hello.php", base_url())).await;
    let busy = busy.await.unwrap();
    eprintln!(
        "m6: ninth={} took={:.2?}; busy failures={:?}",
        ninth.status,
        ninth.took,
        failures(&busy)
    );
    pool.restore().await;
    assert_eq!(ninth.status, StatusCode::OK);
    assert!(ninth.took >= Duration::from_millis(500), "it waited");
    assert!(failures(&busy).is_empty());
}

/// `max_requests = 100`: 8 clients send 1,200 `hello.php`; members are
/// replaced as they reach the limit and no request fails.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running agent; changes app.toml and puts it back"]
async fn m7_request_limit_under_load() {
    let mut pool = Pool::set(Some(2), Some(4), None).await;
    let text = std::fs::read_to_string(app_toml()).unwrap();
    let header = format!("[php.\"{}\"]\n", slot().0);
    std::fs::write(
        app_toml(),
        text.replace(&header, &format!("{header}max_requests = 100\n")),
    )
    .unwrap();
    let outcome = pool.pipe.call(Call::ConfigReload).await;
    assert!(matches!(outcome, Outcome::Result(_)), "{outcome:?}");
    let started = Instant::now();
    let replies = clients("hello.php", 8, 150).await;
    let pids: BTreeSet<&String> = replies.iter().map(|reply| &reply.body).collect();
    eprintln!(
        "m7: requests={} failures={:?} distinct_pids={} wall={:.1?}",
        replies.len(),
        failures(&replies),
        pids.len(),
        started.elapsed()
    );
    pool.restore().await;
    assert!(failures(&replies).is_empty());
    assert!(pids.len() >= 1200 / 100);
}

/// With `idle = 5`: a burst starts 4 members; 8 s later only `min` run.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running agent; changes app.toml and puts it back"]
async fn m8_idle_members_stop() {
    let mut pool = Pool::set(Some(1), Some(4), Some(5)).await;
    let replies = clients("slow.php", 4, 1).await;
    let during = pool.running().await.len();
    tokio::time::sleep(Duration::from_secs(8)).await;
    let after = pool.running().await.len();
    eprintln!(
        "m8: failures={:?} running after the burst={during}, 8 s later={after}",
        failures(&replies)
    );
    pool.restore().await;
    assert_eq!(during, 4);
    assert_eq!(after, 1);
}

/// The time an extra member takes to serve while the only one is busy:
/// `slow.php` holds member 1, then `hello.php` needs a new one.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running agent; changes app.toml and puts it back"]
async fn m9_extra_member_start() {
    let mut pool = Pool::set(Some(1), Some(8), Some(1)).await;
    let mut times = Vec::new();
    for _ in 0..5 {
        // Back to one member.
        let deadline = Instant::now() + Duration::from_secs(10);
        while pool.running().await.len() > 1 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        let busy = tokio::spawn(clients("slow.php", 1, 1));
        tokio::time::sleep(Duration::from_millis(200)).await;
        let extra = get(&client(), &format!("{}/hello.php", base_url())).await;
        assert_eq!(extra.status, StatusCode::OK);
        times.push(extra.took);
        busy.await.unwrap();
    }
    eprintln!("m9: hello.php on a new member took {times:.3?}");
    pool.restore().await;
}

/// `hello.php` requests per second: through nginx and the dispatcher, and
/// FastCGI sent straight to the dispatcher and to a member.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running agent"]
async fn m10_throughput() {
    const N: usize = 2000;
    let mut pipe = Pool::set(None, None, None).await;
    let member = pipe
        .running()
        .await
        .first()
        .map(|status| status.port)
        .expect("a running member");
    let upstream = std::fs::read_to_string(
        root()
            .join("etc")
            .join("nginx")
            .join("upstreams")
            .join(format!("{}.conf", slot().1)),
    )
    .unwrap();
    let dispatcher: u16 = upstream
        .split("127.0.0.1:")
        .nth(1)
        .and_then(|rest| rest.split(';').next())
        .and_then(|port| port.parse().ok())
        .expect("the dispatcher's port in the upstream file");
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/www/hello.php")
        .canonicalize()
        .unwrap();
    let script = script
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_owned();

    let started = Instant::now();
    let replies = clients("hello.php", 1, N).await;
    let http = N as f64 / started.elapsed().as_secs_f64();
    assert!(failures(&replies).is_empty());
    let mut rates = Vec::new();
    for port in [dispatcher, member] {
        let started = Instant::now();
        for _ in 0..N {
            assert!(fastcgi_get(port, &script).await, "FastCGI to {port}");
        }
        rates.push(N as f64 / started.elapsed().as_secs_f64());
    }
    eprintln!(
        "m10: hello.php per second, one client: HTTP via nginx {http:.0}; FastCGI to the dispatcher ({dispatcher}) {:.0}; FastCGI to a member ({member}) {:.0}",
        rates[0], rates[1]
    );
    pipe.restore().await;
}

/// A FastCGI record.
fn record(kind: u8, content: &[u8]) -> Vec<u8> {
    let len = u16::try_from(content.len())
        .expect("a short record")
        .to_be_bytes();
    let mut out = vec![1, kind, 0, 1, len[0], len[1], 0, 0];
    out.extend_from_slice(content);
    out
}

fn name_value(out: &mut Vec<u8>, name: &str, value: &str) {
    for len in [name.len(), value.len()] {
        if len < 128 {
            out.push(len as u8);
        } else {
            out.extend_from_slice(
                &(u32::try_from(len).expect("a short value") | 0x8000_0000).to_be_bytes(),
            );
        }
    }
    out.extend_from_slice(name.as_bytes());
    out.extend_from_slice(value.as_bytes());
}

/// One FastCGI request for `script`: true when php-cgi answered 200 and
/// ended the request.
async fn fastcgi_get(port: u16, script: &str) -> bool {
    const BEGIN_REQUEST: u8 = 1;
    const END_REQUEST: u8 = 3;
    const PARAMS: u8 = 4;
    const STDIN: u8 = 5;
    let mut params = Vec::new();
    for (name, value) in [
        ("SCRIPT_FILENAME", script),
        ("SCRIPT_NAME", "/hello.php"),
        ("REQUEST_METHOD", "GET"),
        ("SERVER_PROTOCOL", "HTTP/1.1"),
        ("GATEWAY_INTERFACE", "CGI/1.1"),
        ("REDIRECT_STATUS", "200"),
    ] {
        name_value(&mut params, name, value);
    }
    let mut request = record(BEGIN_REQUEST, &[0, 1, 0, 0, 0, 0, 0, 0]);
    request.extend(record(PARAMS, &params));
    request.extend(record(PARAMS, &[]));
    request.extend(record(STDIN, &[]));
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)).await else {
        return false;
    };
    if stream.write_all(&request).await.is_err() {
        return false;
    }
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer).await;
    let mut at = 0;
    let mut ended = false;
    let mut stdout = Vec::new();
    while at + 8 <= answer.len() {
        let kind = answer[at + 1];
        let len = usize::from(u16::from_be_bytes([answer[at + 4], answer[at + 5]]));
        let padding = usize::from(answer[at + 6]);
        let content = &answer[at + 8..(at + 8 + len).min(answer.len())];
        match kind {
            6 => stdout.extend_from_slice(content),
            END_REQUEST => ended = true,
            _ => {}
        }
        at += 8 + len + padding;
    }
    let text = String::from_utf8_lossy(&stdout);
    ended && !text.starts_with("Status:") && text.contains("\r\n\r\n")
}
