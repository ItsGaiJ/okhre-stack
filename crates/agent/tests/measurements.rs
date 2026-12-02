// SPDX-License-Identifier: GPL-3.0-or-later

//! Phase 0 Task 2 measurements against a running agent serving
//! `tests/fixtures/www` as the project `spike`. Run one at a time, with the
//! app.toml each one names:
//!
//!   $env:OCHRE_ROOT = 'D:\ochre-dev'
//!   cargo test -p ochre-agent --test measurements -- --ignored --nocapture <name>
//!
//! The project's port is read from `<OCHRE_ROOT>/etc/projects/spike.toml`
//! (`local_port`); `OCHRE_TEST_URL` overrides it.

mod common;

use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, Instant};

use reqwest::StatusCode;

fn base_url() -> String {
    if let Ok(url) = std::env::var("OCHRE_TEST_URL") {
        return url;
    }
    let root = std::env::var("OCHRE_ROOT")
        .expect("set OCHRE_ROOT (or OCHRE_TEST_URL) to reach the running agent");
    let file = Path::new(&root)
        .join("etc")
        .join("projects")
        .join("spike.toml");
    let text = std::fs::read_to_string(&file).expect("read etc/projects/spike.toml");
    let port = text
        .lines()
        .filter_map(|line| line.split_once('='))
        .find(|(key, _)| key.trim() == "local_port")
        .and_then(|(_, value)| value.trim().parse::<u16>().ok())
        .expect("local_port in spike.toml");
    format!("http://127.0.0.1:{port}")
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

/// Measurement 1, with `instances = 3`: 30 concurrent `slow.php` reach exactly
/// 3 members, in about 30 × 2 s / 3 = 20 s.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running agent"]
async fn m1_spread() {
    let client = client();
    let url = format!("{}/slow.php", base_url());
    let started = Instant::now();
    let tasks: Vec<_> = (0..30)
        .map(|_| {
            let client = client.clone();
            let url = url.clone();
            tokio::spawn(async move { get(&client, &url).await })
        })
        .collect();
    let mut pids = BTreeSet::new();
    let mut failed = 0;
    for task in tasks {
        let reply = task.await.unwrap();
        if reply.status == StatusCode::OK {
            pids.insert(reply.body);
        } else {
            failed += 1;
        }
    }
    let wall = started.elapsed();
    eprintln!("m1: pids={pids:?} failed={failed} wall={wall:.1?}");
    assert_eq!(failed, 0);
    assert_eq!(pids.len(), 3);
}

/// Measurement 2: 1,200 sequential `hello.php`. Run once with
/// `max_requests = 0` and once with `max_requests = 500`; both should be all 200.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running agent"]
async fn m2_request_limit() {
    let client = client();
    let url = format!("{}/hello.php", base_url());
    let started = Instant::now();
    let mut pids = BTreeSet::new();
    let mut failures: Vec<StatusCode> = Vec::new();
    for _ in 0..1200 {
        let reply = get(&client, &url).await;
        if reply.status == StatusCode::OK {
            pids.insert(reply.body);
        } else {
            failures.push(reply.status);
        }
    }
    eprintln!(
        "m2: ok={} failures={failures:?} distinct_pids={} wall={:.1?}",
        1200 - failures.len(),
        pids.len(),
        started.elapsed()
    );
    assert!(failures.is_empty());
}

/// Measurement 3a, with `instances = 3`: 100 sequential `selfcall.php`, all
/// 200 and none slower than 1 s.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running agent"]
async fn m3_selfcall_sequential() {
    let client = client();
    let url = format!("{}/selfcall.php", base_url());
    let mut slowest = Duration::ZERO;
    let mut failures = Vec::new();
    for _ in 0..100 {
        let reply = get(&client, &url).await;
        slowest = slowest.max(reply.took);
        if reply.status != StatusCode::OK {
            failures.push(reply.status);
        }
    }
    eprintln!("m3: failures={failures:?} slowest={slowest:.3?}");
    assert!(failures.is_empty());
    assert!(slowest < Duration::from_secs(1));
}

/// Measurement 3b, with `instances = 1`: the inner request finds no idle
/// member, so the outer one hangs until nginx's 30 s timeout (504).
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running agent"]
async fn m3_selfcall_one_instance_hangs() {
    let client = client();
    let reply = get(&client, &format!("{}/selfcall.php", base_url())).await;
    eprintln!("m3b: status={} took={:.1?}", reply.status, reply.took);
    assert_eq!(reply.status, StatusCode::GATEWAY_TIMEOUT);
    assert!(reply.took >= Duration::from_secs(29));
}

/// Measurement 4, with `instances = 3`: k clients loop `selfcall.php` in
/// parallel for k = 1, 2, 3. Records outcomes; asserts nothing.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running agent"]
async fn m4_selfcall_concurrency() {
    const ROUNDS: usize = 10;
    let client = client();
    let url = format!("{}/selfcall.php", base_url());
    for k in 1..=3 {
        let started = Instant::now();
        let tasks: Vec<_> = (0..k)
            .map(|_| {
                let client = client.clone();
                let url = url.clone();
                tokio::spawn(async move {
                    let mut replies = Vec::new();
                    for _ in 0..ROUNDS {
                        replies.push(get(&client, &url).await);
                    }
                    replies
                })
            })
            .collect();
        let mut ok = 0;
        let mut timeouts = 0;
        let mut other = Vec::new();
        let mut slowest = Duration::ZERO;
        for task in tasks {
            for reply in task.await.unwrap() {
                slowest = slowest.max(reply.took);
                match reply.status {
                    StatusCode::OK => ok += 1,
                    StatusCode::GATEWAY_TIMEOUT => timeouts += 1,
                    status => other.push(status),
                }
            }
        }
        eprintln!(
            "m4: k={k} requests={} ok={ok} timeouts={timeouts} other={other:?} slowest={slowest:.1?} wall={:.1?}",
            k * ROUNDS,
            started.elapsed()
        );
    }
}

/// Measurement 5, with `instances = 3`: 8 clients loop `slow.php` for 12 s;
/// after 3 s the test sets `instances = 4` in app.toml and sends
/// `config.reload`. No request may fail and a 4th PID must answer. The test
/// puts app.toml and the pool back to 3 instances afterwards.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running agent; edits <OCHRE_ROOT>/etc/app.toml"]
async fn m5_reload_under_load() {
    let root = std::env::var("OCHRE_ROOT").expect("set OCHRE_ROOT");
    let app_toml = Path::new(&root).join("etc").join("app.toml");
    let original = std::fs::read_to_string(&app_toml).expect("read app.toml");
    assert!(original.contains("instances = 3"), "start from 3 instances");
    // Before app.toml is edited: without an agent the test stops here.
    let mut pipe = common::Client::connect("measurements").await;

    let client = client();
    let url = format!("{}/slow.php", base_url());
    let deadline = Instant::now() + Duration::from_secs(12);
    let workers: Vec<_> = (0..8)
        .map(|_| {
            let client = client.clone();
            let url = url.clone();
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
    std::fs::write(
        &app_toml,
        original.replace("instances = 3", "instances = 4"),
    )
    .expect("write app.toml");
    let reload_started = Instant::now();
    let outcome = pipe.call(ochre_proto::Call::ConfigReload).await;
    let reload_took = reload_started.elapsed();

    let mut pids = BTreeSet::new();
    let mut failures = Vec::new();
    for worker in workers {
        for reply in worker.await.unwrap() {
            if reply.status == StatusCode::OK {
                pids.insert(reply.body);
            } else {
                failures.push(reply.status);
            }
        }
    }

    std::fs::write(&app_toml, &original).expect("restore app.toml");
    let restored = pipe.call(ochre_proto::Call::ConfigReload).await;

    eprintln!(
        "m5: reload={outcome:?} took={reload_took:.1?} pids={pids:?} failures={failures:?} restore={restored:?}"
    );
    assert!(matches!(outcome, ochre_proto::Outcome::Result(_)));
    assert!(failures.is_empty());
    assert_eq!(pids.len(), 4);
}
