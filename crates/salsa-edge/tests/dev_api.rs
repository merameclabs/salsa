//! `--dev`'s agent files (in place of the old `dev-api.json`):
//! `dev-agent.json`, the API's URL and the dev principal, and `dev-agent-key.pem`, its key, for
//! `salsa exec`.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use salsa_edge::oauth::{DEV_AGENT_FILE, DEV_AGENT_KEY_FILE, OLD_DEV_API_FILE};
use salsa_edge::{Edge, EdgeConfig};

async fn bind(state: &Path, dev: bool) -> Edge {
    // No session starts: an adapter program that doesn't exist will do.
    let adapters = salsa_supervisor::Adapters::new("/nonexistent".into());
    let control = salsa_supervisor::in_process(adapters).unwrap();
    let supervisor = salsa_edge::Supervisor::connect(control).await.unwrap();
    let keys = salsa_edge::Keys::connect(salsa_keys::in_process(state).unwrap())
        .await
        .unwrap();
    // Login mode needs a public URL and an OIDC provider, which it doesn't contact at startup.
    let targets = salsa_edge::config::Config {
        oidc: (!dev).then(|| {
            salsa_edge::config::Oidc(std::sync::Arc::new(salsa_control::oidc::Settings {
                issuer: "https://127.0.0.1:9/dex".into(),
                client_id: "salsa".into(),
                client_secret: salsa_control::oidc::ClientSecret::new(b"s".to_vec()),
                scopes: vec!["openid".into()],
                extra_roots: Vec::new(),
            }))
        }),
        ..salsa_edge::config::Config::default()
    };
    Edge::bind(
        EdgeConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            state_dir: state.to_path_buf(),
            web_root: Some(state.to_path_buf()),
            public_url: (!dev).then(|| "https://localhost:8444".to_owned()),
            targets,
            dev,
            ..EdgeConfig::default()
        },
        supervisor,
        keys,
    )
    .await
    .unwrap()
}

fn read(path: &Path) -> serde_json::Map<String, serde_json::Value> {
    match serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap() {
        serde_json::Value::Object(map) => map,
        other => panic!("{other}"),
    }
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[tokio::test]
async fn dev_api_file_is_private() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(DEV_AGENT_FILE);
    let key = dir.path().join(DEV_AGENT_KEY_FILE);
    let old = dir.path().join(OLD_DEV_API_FILE);

    // Without --dev there is no dev principal, and no file; an old build's dev-api.json goes.
    std::fs::write(&old, r#"{"url":"https://127.0.0.1:1","token":"0"}"#).unwrap();
    drop(bind(dir.path(), false).await);
    assert!(!file.exists() && !key.exists());
    assert!(!old.exists(), "login mode deletes a stale dev-api.json");

    std::fs::write(&old, r#"{"url":"https://127.0.0.1:1","token":"0"}"#).unwrap();
    let edge = bind(dir.path(), true).await;
    assert!(!old.exists(), "--dev deletes a stale dev-api.json");
    assert_eq!(mode(&file), 0o600);
    assert_eq!(mode(&key), 0o600);
    let first = read(&file);
    assert_eq!(
        first.keys().collect::<Vec<_>>(),
        ["url", "principal", "key_file", "ca_file"],
        "exactly url, principal, key_file and ca_file, in that order"
    );
    assert_eq!(
        first["url"],
        format!("https://{}", edge.local_addr().unwrap()),
        "the startup line's url"
    );
    assert_eq!(first["principal"], "dev");
    assert_eq!(first["key_file"], DEV_AGENT_KEY_FILE);
    assert_eq!(first["ca_file"], "tls/cert.pem");
    let first_key = std::fs::read_to_string(&key).unwrap();
    assert!(first_key.starts_with("-----BEGIN PRIVATE KEY-----\n"));
    assert!(salsa_control::oauth::client::ClientKey::from_pem(first_key.as_bytes()).is_ok());
    drop(edge);

    // The next start replaces both files by a rename: a hard link to an old one keeps the old
    // content, and the new file is a new inode, with a new key.
    let old_file = dir.path().join("old-dev-agent.json");
    let old_key = dir.path().join("old-dev-agent-key.pem");
    std::fs::hard_link(&file, &old_file).unwrap();
    std::fs::hard_link(&key, &old_key).unwrap();
    // A leftover temporary file with loose permissions doesn't loosen the new files.
    for tmp in [file.with_extension("tmp"), key.with_extension("tmp")] {
        std::fs::write(&tmp, "stale").unwrap();
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    let _edge = bind(dir.path(), true).await;
    assert_eq!(
        read(&old_file),
        first,
        "the old file was replaced, not rewritten"
    );
    assert_eq!(std::fs::read_to_string(&old_key).unwrap(), first_key);
    for (new, old) in [(&file, &old_file), (&key, &old_key)] {
        assert_ne!(
            std::fs::metadata(new).unwrap().ino(),
            std::fs::metadata(old).unwrap().ino()
        );
        assert_eq!(mode(new), 0o600);
        assert!(!new.with_extension("tmp").exists());
    }
    assert_ne!(
        std::fs::read_to_string(&key).unwrap(),
        first_key,
        "each start makes a new key"
    );
}
