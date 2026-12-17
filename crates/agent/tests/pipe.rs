// SPDX-License-Identifier: GPL-3.0-or-later

//! Phase 0 Task 3 checks against a running agent (3 php84 members and nginx):
//!
//!   cargo test -p ochre-agent --test pipe -- --ignored --test-threads 1

mod common;

use std::time::Duration;

use common::Client;
use ochre_proto::{
    Call, ErrorCode, Event, Hello, LogsTail, NginxUse, Outcome, PathParams, ProjectId,
    ProjectRecord, ServerMessage, ServiceState, ServiceStatus, SlotParams, Subscribe, Target, Tool,
    ToolParams, Topic,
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
    // Only agent.shutdown is taken after a mismatch.
    client.send_line(r#"{"id":2,"method":"status.list"}"#).await;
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
        delete_data: false,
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
    assert_eq!(running["selected"], true);
    let outcome = client
        .call(Call::NginxUse(NginxUse { slot: "0.1".into() }))
        .await;
    assert_eq!(error_code(&outcome), ErrorCode::SlotNotFound);
    let member = list.iter().find(|s| s.service == "php84-1").unwrap();
    assert_eq!(member.used_by, ["spike"]);

    let projects = result(client.call(Call::ProjectList).await);
    let spike = projects
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "spike")
        .expect("the spike project");
    assert_eq!(spike["state"], "enabled");
    assert!(
        spike["urls"][0]
            .as_str()
            .unwrap()
            .starts_with("http://localhost:15")
    );
    let dollar = std::env::temp_dir().join("ochre $test");
    std::fs::create_dir_all(&dollar).unwrap();
    let outcome = client
        .call(Call::ProjectSuggest(PathParams {
            path: dollar.display().to_string(),
        }))
        .await;
    let record: ProjectRecord = serde_json::from_value(result(outcome)).unwrap();
    let outcome = client.call(Call::ProjectAdd(record)).await;
    std::fs::remove_dir(&dollar).unwrap();
    assert_eq!(error_code(&outcome), ErrorCode::PathNotAllowed);
    let Outcome::Error(error) = &outcome else {
        unreachable!()
    };
    assert_eq!(error.params["reason"], "characters");
    let outcome = client
        .call(Call::ProjectEnable(ProjectId { id: "nope".into() }))
        .await;
    assert_eq!(error_code(&outcome), ErrorCode::ProjectNotFound);
    let outcome = client
        .call(Call::SlotRemove(SlotParams {
            tool: Tool::Nginx,
            slot: running["slot"].as_str().unwrap().to_owned(),
            unverified: false,
            delete_data: false,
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

/// Phase 1 Task 4: a pool runs while an enabled project uses its PHP version,
/// nginx while any project is enabled. Disables `spike`, then enables it again.
#[tokio::test]
#[ignore = "needs a running agent; disables the spike project for a moment"]
async fn disabling_the_last_project_stops_its_pool() {
    let mut client = Client::connect("test").await;
    let names = |value: Value| -> Vec<String> {
        let list: Vec<ServiceStatus> = serde_json::from_value(value).unwrap();
        list.into_iter().map(|s| s.service).collect()
    };
    let spike = || ProjectId { id: "spike".into() };

    let disabled = result(client.call(Call::ProjectDisable(spike())).await);
    assert_eq!(disabled["state"], "disabled");
    let after = names(result(client.call(Call::StatusList).await));
    let enabled = result(client.call(Call::ProjectEnable(spike())).await);
    assert_eq!(after, Vec::<String>::new());

    assert_eq!(enabled["state"], "enabled");
    let list: Vec<ServiceStatus> =
        serde_json::from_value(result(client.call(Call::StatusList).await)).unwrap();
    let running: Vec<(&str, ServiceState)> =
        list.iter().map(|s| (s.service.as_str(), s.state)).collect();
    assert_eq!(
        running,
        [
            ("php84-1", ServiceState::Running),
            ("php84-2", ServiceState::Running),
            ("php84-3", ServiceState::Running),
            ("nginx", ServiceState::Running),
        ]
    );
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

/// A broken snippet makes `nginx -t` fail. `config.reload` must return
/// `nginx_config_invalid` with nginx's output and leave the running config
/// alone. Writes `etc/projects/spike.d/locations.conf` and removes it.
#[tokio::test]
#[ignore = "needs a running agent; writes a snippet of the spike project"]
async fn invalid_nginx_config_is_rejected() {
    let root = std::env::var("OCHRE_ROOT").expect("set OCHRE_ROOT");
    let snippets = std::path::Path::new(&root)
        .join("etc")
        .join("projects")
        .join("spike.d");
    let snippet = snippets.join("locations.conf");
    let live_conf = std::path::Path::new(&root)
        .join("etc")
        .join("nginx")
        .join("projects")
        .join("spike.conf");
    let live_before = std::fs::read_to_string(&live_conf).unwrap();
    assert!(!snippet.exists(), "{} is the user's", snippet.display());
    // Before the snippet is written: without an agent the test stops here.
    let mut client = Client::connect("test").await;

    let created_dir = !snippets.exists();
    std::fs::create_dir_all(&snippets).unwrap();
    std::fs::write(&snippet, "nope_directive on;\n").unwrap();
    let outcome = client.call(Call::ConfigReload).await;
    std::fs::remove_file(&snippet).unwrap();
    if created_dir {
        std::fs::remove_dir(&snippets).unwrap();
    }

    let Outcome::Error(error) = outcome else {
        panic!("reload should fail, got {outcome:?}");
    };
    println!("{error:?}");
    assert_eq!(error.code, ErrorCode::NginxConfigInvalid);
    assert!(
        error.params["output"]
            .as_str()
            .unwrap()
            .contains("nope_directive")
    );
    assert_eq!(std::fs::read_to_string(&live_conf).unwrap(), live_before);
    assert!(
        !std::path::Path::new(&root)
            .join("etc")
            .join("nginx.staging")
            .exists()
    );
}
