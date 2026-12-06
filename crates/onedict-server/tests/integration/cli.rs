use std::process::Command;

use serde_json::{Value, json};

fn cli() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_onedict-server"));
    cmd.env_remove("ONEDICT_SERVER_DATA_DIR");
    cmd
}

fn sample_oidc(issuer: &str) -> Value {
    json!({
        "issuer": issuer,
        "client_id": "anki-test",
        "client_secret": "secret",
        "public_url": "http://127.0.0.1:8766"
    })
}

#[test]
fn invalid_configuration_does_not_create_storage() {
    let data = tempfile::tempdir().unwrap();
    let unused = data.path().join("must-not-exist");
    let config = data.path().join("settings.json");
    for (text, expected) in [
        (
            json!({"listen": "invalid address", "oidc": sample_oidc("https://id.example.com")}),
            "invalid socket address",
        ),
        (
            json!({"unknown_setting": true, "oidc": sample_oidc("https://id.example.com")}),
            "unknown field",
        ),
        (json!({"listen": "127.0.0.1:0"}), "missing field `oidc`"),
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
        serde_json::to_vec(&json!({
            "listen": listener.local_addr().unwrap(),
            "oidc": sample_oidc("https://id.example.com")
        }))
        .unwrap(),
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

    use axum::routing::get;
    use axum::{Json, Router};
    use onedict_server_sync::AccountStore;

    use crate::support::{RestClient, provision_user, serve};

    let idp_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let issuer = format!("http://{}", idp_listener.local_addr().unwrap());
    let issuer_for_route = issuer.clone();
    let idp_app = Router::new()
        .route(
            "/.well-known/openid-configuration",
            get(move || {
                let iss = issuer_for_route.clone();
                async move {
                    Json(json!({
                        "issuer": iss,
                        "authorization_endpoint": format!("{iss}/authorize"),
                        "token_endpoint": format!("{iss}/token"),
                        "jwks_uri": format!("{iss}/jwks"),
                        "response_types_supported": ["code"],
                        "subject_types_supported": ["public"],
                        "id_token_signing_alg_values_supported": ["RS256"],
                    }))
                }
            }),
        )
        .route("/jwks", get(|| async { Json(json!({"keys": []})) }));
    let (stop_idp, idp_task) = serve(idp_listener, idp_app);

    let data = tempfile::tempdir().unwrap();
    let store = AccountStore::open(data.path()).unwrap();
    let user = provision_user(&store, "test@example.com").await;
    store.shutdown().await.unwrap();

    std::fs::write(
        data.path().join("config.json"),
        serde_json::to_vec(&json!({
            "listen": "127.0.0.1:0",
            "oidc": sample_oidc(&issuer)
        }))
        .unwrap(),
    )
    .unwrap();

    struct Service {
        child: Child,
        stderr: BufReader<ChildStderr>,
        api: RestClient,
        secret: String,
    }
    impl Service {
        fn start(data: &Path, api_token: &str) -> Self {
            let mut child = cli()
                .args(["--data-dir"])
                .arg(data)
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut stderr = BufReader::new(child.stderr.take().unwrap());
            let mut line = String::new();
            let mut seen = String::new();
            let url = loop {
                line.clear();
                let n = stderr.read_line(&mut line).unwrap();
                assert!(n > 0, "service exited:\n{seen}");
                seen.push_str(&line);
                if let Some(addr) = line.trim().strip_prefix("Listening on ") {
                    break addr.to_owned();
                }
            };
            Self {
                child,
                stderr,
                api: RestClient::new(url, api_token),
                secret: api_token.to_owned(),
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
            assert!(!logs.contains(&self.secret));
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

    let service = Service::start(data.path(), &user.api_token);
    let note = service.api.add_note("persisted", "across restart").await;
    let (nid, cid) = (
        note["id"].as_i64().unwrap(),
        note["card_ids"][0].as_i64().unwrap(),
    );
    service.stop().await;

    let reopened = Service::start(data.path(), &user.api_token);
    assert_eq!(
        reopened.api.get(&format!("/v1/notes/{nid}")).await["fields"]["Front"],
        "persisted"
    );
    assert_eq!(
        reopened.api.get(&format!("/v1/cards/{cid}")).await["note_id"],
        nid
    );
    reopened.stop().await;

    let _ = stop_idp.send(());
    idp_task.await.unwrap();
}
