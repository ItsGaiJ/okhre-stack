// SPDX-License-Identifier: GPL-3.0-or-later

//! Phase 2 Task 3's done-when, with a fake Mailpit (`examples/fake_mailpit.rs`):
//! it installs from a zip, runs with `run = true` across an agent restart,
//! does not start on a port another program holds, and keeps its data folder
//! on remove. The test starts its own agent on a temporary root, so no other
//! agent of this user may run:
//!
//!   cargo build -p okhre-agent --example fake_mailpit
//!   cargo test -p okhre-agent --test services -- --ignored

mod common;

use std::fs::File;
use std::io::Write;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::Client;
use okhre_proto::{
    Call, ErrorCode, Outcome, ServiceSetRun, ServiceState, ServiceStatus, SlotInstall, SlotParams,
    Target, Tool,
};
use serde_json::Value;

const FAKE_VERSION: &str = "1.29.1";
const AGENT_START: Duration = Duration::from_secs(30);
const SETTLE: Duration = Duration::from_secs(15);

/// The agent under test; killed with its children if the test fails.
struct Agent(Child);

impl Agent {
    async fn start(root: &Path) -> (Agent, Client) {
        let child = Command::new(env!("CARGO_BIN_EXE_okhre-agent"))
            .arg("--root")
            .arg(root)
            .stdout(Stdio::null())
            .spawn()
            .expect("start the agent");
        let client = Client::connect_when_up("test", AGENT_START).await;
        (Agent(child), client)
    }

    async fn stop(mut self, mut client: Client) {
        result(client.call(Call::AgentShutdown).await);
        let started = Instant::now();
        while self.0.try_wait().expect("wait for the agent").is_none() {
            assert!(started.elapsed() < AGENT_START, "the agent did not exit");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn result(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Result(value) => value,
        Outcome::Error(error) => panic!("expected a result, got {error:?}"),
    }
}

fn error_code(outcome: &Outcome) -> ErrorCode {
    match outcome {
        Outcome::Error(error) => error.code,
        Outcome::Result(result) => panic!("expected an error, got {result}"),
    }
}

fn target(name: &str) -> Target {
    Target {
        name: name.to_owned(),
    }
}

/// Built by `cargo build --example fake_mailpit` into `target/debug/examples`.
/// Newer Cargo puts this test deeper (`build/<package>/<hash>/out`), so look
/// up from it.
fn fake_exe() -> PathBuf {
    let test = std::env::current_exe().expect("locate the test");
    test.ancestors()
        .map(|dir| dir.join("examples").join("fake_mailpit.exe"))
        .find(|exe| exe.is_file())
        .unwrap_or_else(|| {
            panic!(
                "no examples/fake_mailpit.exe above {}: cargo build -p okhre-agent --example fake_mailpit",
                test.display()
            )
        })
}

/// A zip named and laid out as Mailpit publishes it.
fn fake_zip(dir: &Path) -> PathBuf {
    let path = dir.join("mailpit-windows-amd64.zip");
    let mut zip = zip::ZipWriter::new(File::create(&path).expect("create the zip"));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("mailpit.exe", options)
        .expect("add mailpit.exe");
    zip.write_all(&std::fs::read(fake_exe()).expect("read the fake"))
        .expect("write mailpit.exe");
    zip.start_file("LICENSE", options).expect("add LICENSE");
    zip.write_all(b"MIT").expect("write LICENSE");
    zip.finish().expect("finish the zip");
    path
}

async fn status(client: &mut Client, name: &str) -> Option<ServiceStatus> {
    let list: Vec<ServiceStatus> =
        serde_json::from_value(result(client.call(Call::StatusList).await)).expect("status list");
    list.into_iter().find(|status| status.service == name)
}

async fn wait_for(client: &mut Client, name: &str, state: ServiceState) -> ServiceStatus {
    let started = Instant::now();
    loop {
        let found = status(client, name).await;
        if let Some(found) = &found
            && found.state == state
        {
            return found.clone();
        }
        assert!(
            started.elapsed() < SETTLE,
            "{name} did not reach {state:?}: {found:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn remove(delete_data: bool) -> Call {
    Call::SlotRemove(SlotParams {
        tool: Tool::Mailpit,
        slot: "1.29".to_owned(),
        unverified: false,
        delete_data,
    })
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "starts its own agent: no other agent of this user may run"]
async fn a_fake_mailpit_installs_runs_and_keeps_its_data() {
    let base = std::env::temp_dir().join(format!("okhre-services-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("root");
    let downloads = base.join("downloads");
    std::fs::create_dir_all(&root).expect("create the root");
    std::fs::create_dir_all(&downloads).expect("create the downloads");
    let zip = fake_zip(&downloads);
    let install = |unverified| {
        Call::SlotInstall(SlotInstall {
            tool: Tool::Mailpit,
            version: None,
            file: Some(zip.display().to_string()),
            unverified,
        })
    };

    let (agent, mut client) = Agent::start(&root).await;
    // No index lists the file: it installs only once the user accepts that.
    let outcome = client.call(install(false)).await;
    assert_eq!(error_code(&outcome), ErrorCode::ChecksumUnavailable);
    let installed = result(client.call(install(true)).await);
    assert_eq!(installed["version"], FAKE_VERSION);
    assert_eq!(installed["slot"], "1.29");
    assert_eq!(installed["verified"], false);
    assert!(zip.is_file(), "the user's zip stays where it is");
    assert!(root.join("bin/mailpit/1.29.1/mailpit.exe").is_file());
    let app_toml = std::fs::read_to_string(root.join("etc/app.toml")).expect("app.toml");
    assert!(app_toml.contains("[mailpit]"), "{app_toml}");
    assert!(app_toml.contains("web_port = "), "{app_toml}");
    assert_eq!(
        status(&mut client, "mailpit").await.map(|s| s.state),
        Some(ServiceState::Stopped)
    );

    let set_run = Call::ServiceSetRun(ServiceSetRun {
        tool: Tool::Mailpit,
        slot: None,
        run: true,
    });
    let running: ServiceStatus =
        serde_json::from_value(result(client.call(set_run).await)).expect("a status");
    assert_eq!(running.state, ServiceState::Running, "{running:?}");
    let app_toml = std::fs::read_to_string(root.join("etc/app.toml")).expect("app.toml");
    assert!(app_toml.contains("run = true"), "{app_toml}");

    agent.stop(client).await;
    let (agent, mut client) = Agent::start(&root).await;
    let restarted = wait_for(&mut client, "mailpit", ServiceState::Running).await;

    // Another program on the SMTP port: the start fails and names it.
    result(client.call(Call::ServiceStop(target("mailpit"))).await);
    let holder = TcpListener::bind((Ipv4Addr::LOCALHOST, restarted.port)).expect("hold the port");
    result(client.call(Call::ServiceStart(target("mailpit"))).await);
    let failed = wait_for(&mut client, "mailpit", ServiceState::Failed).await;
    let error = failed.error.expect("an error on the failed service");
    assert_eq!(error.code, ErrorCode::PortInUse);
    assert_eq!(error.params["port"], restarted.port);
    assert_eq!(error.params["pid"], std::process::id());
    drop(holder);
    result(client.call(Call::ServiceStart(target("mailpit"))).await);
    let again = wait_for(&mut client, "mailpit", ServiceState::Running).await;
    assert!(again.error.is_none(), "{again:?}");

    // Remove keeps the data and says where it is.
    let data = root.join("data").join("mailpit");
    assert!(data.join("mailpit.db").is_file());
    let removed = result(client.call(remove(false)).await);
    assert_eq!(removed["warnings"][0]["code"], "data_kept", "{removed}");
    let kept = removed["warnings"][0]["params"]["path"]
        .as_str()
        .expect("a path");
    assert!(Path::new(kept).ends_with("data/mailpit"), "{kept}");
    assert!(data.join("mailpit.db").is_file());
    assert!(!root.join("bin/mailpit/1.29.1").exists());
    assert!(status(&mut client, "mailpit").await.is_none());

    // Installed again, it runs at once (`run` stayed on); with delete_data,
    // its data goes too.
    result(client.call(install(true)).await);
    wait_for(&mut client, "mailpit", ServiceState::Running).await;
    let removed = result(client.call(remove(true)).await);
    assert!(!data.exists(), "{removed}");
    assert_eq!(removed["warnings"], serde_json::json!([]));

    agent.stop(client).await;
    let _ = std::fs::remove_dir_all(&base);
}
