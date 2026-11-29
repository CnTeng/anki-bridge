use std::process::Command;

use serde_json::json;

fn cli() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_anki-bridge"));
    cmd.env_remove("ANKI_BRIDGE_DATA_DIR");
    cmd
}

#[test]
fn invalid_configuration_does_not_create_storage() {
    let data = tempfile::tempdir().unwrap();
    let unused = data.path().join("must-not-exist");
    let config = data.path().join("settings.json");
    for (text, expected) in [
        (
            json!({"listen": "invalid address"}),
            "invalid socket address",
        ),
        (json!({"unknown_setting": true}), "unknown field"),
    ] {
        std::fs::write(&config, serde_json::to_vec(&text).unwrap()).unwrap();
        let out = cli()
            .args(["--data-dir"])
            .arg(&unused)
            .arg("--config")
            .arg(&config)
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8(out.stderr).unwrap().contains(expected));
        assert!(!unused.exists());
    }
    let out = cli()
        .args(["--data-dir"])
        .arg(&unused)
        .arg("--config")
        .arg(data.path().join("missing.json"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("Could not read configuration")
    );
    assert!(!unused.exists());
}

#[test]
fn occupied_port_does_not_create_storage() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let data = tempfile::tempdir().unwrap();
    let config = data.path().join("settings.json");
    let unused = data.path().join("unused");
    std::fs::write(
        &config,
        serde_json::to_vec(&json!({"listen": listener.local_addr().unwrap()})).unwrap(),
    )
    .unwrap();
    let out = cli()
        .args(["--data-dir"])
        .arg(&unused)
        .arg("--config")
        .arg(&config)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("Could not listen")
    );
    assert!(!unused.exists());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn process_lifecycle_persists_state_across_restart() {
    use std::io::{BufRead, BufReader, Read};
    use std::path::Path;
    use std::process::{Child, ChildStderr, Stdio};

    use crate::support::{RestClient, TEST_KEY, write_users};

    struct Service {
        child: Child,
        stderr: BufReader<ChildStderr>,
        api: RestClient,
    }
    impl Service {
        fn start(data: &Path) -> Self {
            std::fs::create_dir_all(data).unwrap();
            std::fs::write(data.join("config.json"), r#"{"listen":"127.0.0.1:0"}"#).unwrap();
            if !data.join("users.json").exists() {
                write_users(data, &[("test", TEST_KEY)]);
            }
            let mut child = cli()
                .args(["--data-dir"])
                .arg(data)
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut stderr = BufReader::new(child.stderr.take().unwrap());
            let mut line = String::new();
            let url = loop {
                line.clear();
                assert!(stderr.read_line(&mut line).unwrap() > 0, "service exited");
                if let Some(addr) = line.trim().strip_prefix("Listening on ") {
                    break addr.to_owned();
                }
            };
            Self {
                child,
                stderr,
                api: RestClient::new(url, TEST_KEY),
            }
        }

        async fn stop(mut self) {
            assert!(
                Command::new("kill")
                    .args(["-TERM", &self.child.id().to_string()])
                    .status()
                    .unwrap()
                    .success()
            );
            let status = self.child.wait().unwrap();
            let mut logs = String::new();
            self.stderr.read_to_string(&mut logs).unwrap();
            assert!(status.success(), "{status}\n{logs}");
            assert!(logs.contains("collection closed"), "{logs}");
            assert!(!logs.contains(TEST_KEY));
            assert!(
                self.api
                    .http
                    .get(format!("{}/health", self.api.url))
                    .send()
                    .await
                    .is_err()
            );
        }
    }
    impl Drop for Service {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    let data = tempfile::tempdir().unwrap();
    let service = Service::start(data.path());
    let note = service.api.add_note("persisted", "across restart").await;
    let (nid, cid) = (
        note["id"].as_i64().unwrap(),
        note["card_ids"][0].as_i64().unwrap(),
    );
    service.stop().await;

    let reopened = Service::start(data.path());
    assert_eq!(
        reopened.api.get(&format!("/v1/notes/{nid}")).await["fields"]["Front"],
        "persisted"
    );
    assert_eq!(
        reopened.api.get(&format!("/v1/cards/{cid}")).await["note_id"],
        nid
    );
    reopened.stop().await;
}
