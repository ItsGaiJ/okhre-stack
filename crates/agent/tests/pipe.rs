// SPDX-License-Identifier: GPL-3.0-or-later

//! Phase 0 Task 3 checks against a running agent (3 php84 members and nginx):
//!
//!   cargo test -p ochre-agent --test pipe -- --ignored --test-threads 1

mod common;

use std::time::Duration;

use common::Client;
use ochre_proto::{
    Call, ErrorCode, Event, Hello, LogsTail, Outcome, ServerMessage, ServiceState, ServiceStatus,
    SlotParams, Subscribe, Target, Tool, ToolParams, Topic,
};
use serde_json::Value;

fn target(name: &str) -> Target {
    Target {
        name: name.to_owned(),
    }
}

fn error_code(outcome: &Outcome) -> ErrorCode {
    match outcome {
        Outcome::Error(error) => error.code,
        Outcome::Result(result) => panic!("expected an error, got {result}"),
    }
}

fn result(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Result(value) => value,
        Outcome::Error(error) => panic!("expected a result, got {error:?}"),
    }
}

#[tokio::test]
#[ignore = "needs a running agent"]
async fn handshake_comes_first() {
    let mut client = Client::open().await;
    client.send_line(r#"{"id":1,"method":"status.list"}"#).await;
    let Some(ServerMessage::Response(response)) = client.read().await else {
        panic!("no response");
    };
    assert_eq!(error_code(&response.outcome), ErrorCode::ProtocolMismatch);
    assert!(client.read().await.is_none(), "connection should close");

    let mut client = Client::open().await;
    let outcome = client
        .call(Call::Hello(Hello {
            protocol: 99,
            client: "test".into(),
            version: "0".into(),
        }))
        .await;
    assert_eq!(error_code(&outcome), ErrorCode::ProtocolMismatch);
    assert!(client.read().await.is_none(), "connection should close");
}

#[tokio::test]
#[ignore = "needs a running agent"]
async fn every_method_answers() {
    let mut client = Client::connect("test").await;

    let list: Vec<ServiceStatus> =
        serde_json::from_value(result(client.call(Call::StatusList).await)).unwrap();
    let names: Vec<&str> = list.iter().map(|s| s.service.as_str()).collect();
    assert_eq!(names, ["php84-1", "php84-2", "php84-3", "nginx"]);

    let lines = result(
        client
            .call(Call::LogsTail(LogsTail {
                service: "nginx".into(),
                lines: 5,
            }))
            .await,
    );
    assert!(lines["lines"].is_array());

    let outcome = client.call(Call::ServiceStart(target("php84-1"))).await;
    assert_eq!(error_code(&outcome), ErrorCode::ServiceAlreadyRunning);
    let outcome = client.call(Call::ServiceStop(target("php99"))).await;
    assert_eq!(error_code(&outcome), ErrorCode::ServiceNotFound);
    let outcome = client
        .call(Call::LogsTail(LogsTail {
            service: "php84".into(),
            lines: 1,
        }))
        .await;
    assert_eq!(error_code(&outcome), ErrorCode::ServiceNotFound);

    assert_eq!(
        result(client.call(Call::ConfigReload).await),
        serde_json::json!({})
    );

    let stopped = result(client.call(Call::ServiceStop(target("php84-3"))).await);
    assert_eq!(stopped["stopped"], serde_json::json!(["php84-3"]));
    let started = result(client.call(Call::ServiceStart(target("php84"))).await);
    assert_eq!(started["started"], serde_json::json!(["php84-3"]));
    let restarted = result(client.call(Call::ServiceRestart(target("php84-3"))).await);
    assert_eq!(restarted["restarted"], serde_json::json!(["php84-3"]));

    let slots = result(
        client
            .call(Call::SlotList(ToolParams { tool: Tool::Php }))
            .await,
    );
    assert_eq!(slots["slots"][0]["slot"], "8.4");
    let php = |slot: &str| SlotParams {
        tool: Tool::Php,
        slot: slot.to_owned(),
        unverified: false,
    };
    let outcome = client.call(Call::SlotRemove(php("8.4"))).await;
    assert_eq!(error_code(&outcome), ErrorCode::SlotInUse);
    let outcome = client.call(Call::SlotRollback(php("7.0"))).await;
    assert_eq!(error_code(&outcome), ErrorCode::SlotNotFound);
    let nginx = result(
        client
            .call(Call::SlotList(ToolParams { tool: Tool::Nginx }))
            .await,
    );
    let running = &nginx["slots"][0];
    assert_eq!(running["used_by"], serde_json::json!(["spike"]));
    let outcome = client
        .call(Call::SlotRemove(SlotParams {
            tool: Tool::Nginx,
            slot: running["slot"].as_str().unwrap().to_owned(),
            unverified: false,
        }))
        .await;
    assert_eq!(error_code(&outcome), ErrorCode::SlotInUse);
    let rescanned = result(client.call(Call::SlotRescan).await);
    assert_eq!(rescanned["added"], serde_json::json!([]));

    client.send_line(r#"{"id":90,"method":"nope"}"#).await;
    client.send_line("{broken").await;
    for expected in [
        (Some(90), ErrorCode::UnknownMethod),
        (None, ErrorCode::InvalidParams),
    ] {
        let Some(ServerMessage::Response(response)) = client.read().await else {
            panic!("no response");
        };
        assert_eq!((response.id, error_code(&response.outcome)), expected);
    }
}

/// The Task 3 "done" check: two clients connected at once receive the same
/// `status_changed` events.
#[tokio::test]
#[ignore = "needs a running agent"]
async fn two_clients_see_the_same_status_events() {
    let mut a = Client::connect("test-a").await;
    let mut b = Client::connect("test-b").await;
    for client in [&mut a, &mut b] {
        let subscribe = Call::Subscribe(Subscribe {
            topics: vec![Topic::Status],
        });
        assert_eq!(result(client.call(subscribe).await), serde_json::json!({}));
    }

    result(a.call(Call::ServiceRestart(target("php84-2"))).await);

    let mut seen = Vec::new();
    for client in [&mut a, &mut b] {
        let mut states = Vec::new();
        while let Some(event) = client.next_event(Duration::from_secs(15)).await {
            if let Event::StatusChanged(status) = event
                && status.service == "php84-2"
            {
                states.push((status.state, status.pid));
                if status.state == ServiceState::Running {
                    break;
                }
            }
        }
        seen.push(states);
    }
    println!("client a: {:?}\nclient b: {:?}", seen[0], seen[1]);
    assert_eq!(seen[0], seen[1]);
    // A spawn publishes `starting` twice: before and after the PID is known.
    let mut states: Vec<ServiceState> = seen[0].iter().map(|(state, _)| *state).collect();
    states.dedup();
    assert_eq!(
        states,
        [
            ServiceState::Stopping,
            ServiceState::Stopped,
            ServiceState::Starting,
            ServiceState::Running,
        ]
    );
}

/// A site whose root contains `$` makes `nginx -t` fail (nginx reads `$nope`
/// as a variable). `config.reload` must return `nginx_config_invalid` with
/// nginx's output and leave the running config alone. Edits app.toml and
/// restores it.
#[tokio::test]
#[ignore = "needs a running agent; edits <OCHRE_ROOT>/etc/app.toml"]
async fn invalid_nginx_config_is_rejected() {
    let root = std::env::var("OCHRE_ROOT").expect("set OCHRE_ROOT");
    let app_toml = std::path::Path::new(&root).join("etc").join("app.toml");
    let live_conf = std::path::Path::new(&root)
        .join("etc")
        .join("nginx")
        .join("nginx.conf");
    let original = std::fs::read_to_string(&app_toml).unwrap();
    let live_before = std::fs::read_to_string(&live_conf).unwrap();
    // Before app.toml is edited: without an agent the test stops here.
    let mut client = Client::connect("test").await;

    let broken = format!(
        "{original}\n[[site]]\nname = \"bad\"\nroot = \"D:/nowhere/$nope\"\ndomain = \"bad.test\"\nphp = \"8.4\"\n"
    );
    std::fs::write(&app_toml, broken).unwrap();
    let outcome = client.call(Call::ConfigReload).await;
    std::fs::write(&app_toml, &original).unwrap();

    let Outcome::Error(error) = outcome else {
        panic!("reload should fail, got {outcome:?}");
    };
    println!("{error:?}");
    assert_eq!(error.code, ErrorCode::NginxConfigInvalid);
    assert!(error.params["output"].as_str().unwrap().contains("nope"));
    assert_eq!(std::fs::read_to_string(&live_conf).unwrap(), live_before);
    assert!(
        !std::path::Path::new(&root)
            .join("etc")
            .join("nginx.staging")
            .exists()
    );
}
