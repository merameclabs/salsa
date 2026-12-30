//! The keys process's end of the edge ⇄ keys channel:
//! it answers requests in the order they arrive, echoing their `id`, until the edge closes the
//! channel. Each `Secrets` request reads the vault anew. Recordings' data keys are made and opened
//! with the recording key. Anchors are signed with the anchor key, which signs
//! nothing else, VAPID tokens with the push key, and a node's
//! hellos with its node key.

use std::sync::Arc;

use salsa_ipc::keys::{FromKeys, ToKeys};
use salsa_ipc::{Channel, IpcError, IpcSocket, Secret};

use crate::anchor::AnchorKey;
use crate::node::NodeKey;
use crate::recording::RecordingKey;
use crate::store::KeyStore;
use crate::template;
use crate::vault::SecretStore;

/// Serves the channel on `socket`: hellos, then each request in turn. `Ok` when the edge closes
/// the channel, which is also what an edge that died with a request or an answer in flight did
/// ([`edge_gone`]); any other IPC error (a bad message, another version) is the reason to exit 1.
pub async fn serve(
    socket: IpcSocket,
    store: Arc<dyn KeyStore>,
    vault: Arc<dyn SecretStore>,
    recording: Arc<RecordingKey>,
    anchor: Arc<AnchorKey>,
    node: Arc<NodeKey>,
) -> Result<(), IpcError> {
    socket.hello(Channel::Keys).await?;
    loop {
        let request = match socket.recv::<ToKeys>().await {
            Ok(Some(request)) => request,
            Ok(None) => return Ok(()),
            Err(e) => return closed_by_the_edge(e),
        };
        let answer = answer(
            store.as_ref(),
            vault.as_ref(),
            &recording,
            &anchor,
            &node,
            request,
            now(),
        );
        if let Err(e) = socket.send(&answer).await {
            return closed_by_the_edge(e);
        }
    }
}

/// `Ok` for an error that only says the edge's end of the channel is closed.
fn closed_by_the_edge(e: IpcError) -> Result<(), IpcError> {
    if edge_gone(&e) {
        tracing::debug!("the edge's end of the keys channel closed with a message in flight: {e}");
        Ok(())
    } else {
        Err(e)
    }
}

/// Whether `e` says no more than that the edge's end of the channel is closed. An edge that dies
/// with nothing in flight shows as the end of the stream. One that dies with an answer of ours
/// unread shows as a reset, on the next receive or send, and one that dies before its answer is
/// sent as a closed socket. Each is the edge's exit and not a failure of this process: `salsa
/// serve` names the process that exited with a failure as the one that took it down, and that is
/// the edge (kill -9 of the edge under keys traffic was logged as `the keys process exited`).
fn edge_gone(e: &IpcError) -> bool {
    use std::io::ErrorKind::{BrokenPipe, ConnectionReset};
    match e {
        IpcError::Closed => true,
        IpcError::Io(e) => matches!(e.kind(), ConnectionReset | BrokenPipe),
        _ => false,
    }
}

/// The answer to one request.
pub fn answer(
    store: &dyn KeyStore,
    vault: &dyn SecretStore,
    recording_key: &RecordingKey,
    anchor_key: &AnchorKey,
    node_key: &NodeKey,
    request: ToKeys,
    now: u64,
) -> FromKeys {
    match request {
        ToKeys::NodeKey { id } => FromKeys::NodeKey {
            id,
            kid: node_key.kid().to_owned(),
            public_key: node_key.public_key().to_vec(),
        },
        ToKeys::AnchorKey { id } => FromKeys::AnchorKey {
            id,
            kid: anchor_key.kid().to_owned(),
            public_key: anchor_key.public_key().to_vec(),
        },
        ToKeys::SignHello { id, message } => match node_key.sign(&message) {
            Ok(signature) => FromKeys::HelloSigned {
                id,
                kid: node_key.kid().to_owned(),
                signature,
            },
            Err(reason) => {
                tracing::warn!(%reason, "hello signing refused");
                FromKeys::Refused { id, reason }
            }
        },
        ToKeys::SignAnchor { id, message } => match anchor_key.sign(&message) {
            Ok(signature) => FromKeys::AnchorSigned {
                id,
                kid: anchor_key.kid().to_owned(),
                signature,
            },
            Err(reason) => {
                tracing::warn!(%reason, "anchor signing refused");
                FromKeys::Refused { id, reason }
            }
        },
        ToKeys::NewRecordingKey { id, recording } => match recording_key.new_data_key(&recording) {
            Ok((key, wrapped)) => {
                let kek = recording_key.kek().to_owned();
                tracing::info!(%recording, %kek, "recording key made");
                FromKeys::RecordingKey {
                    id,
                    kek,
                    key: Secret::new(key.to_vec()),
                    wrapped,
                }
            }
            Err(reason) => {
                tracing::warn!(%recording, %reason, "recording key refused");
                FromKeys::Refused { id, reason }
            }
        },
        ToKeys::OpenRecordingKey {
            id,
            recording,
            kek,
            wrapped,
        } => match recording_key.open_data_key(&recording, &kek, &wrapped) {
            Ok(key) => {
                tracing::info!(%recording, "recording key opened");
                FromKeys::RecordingKey {
                    id,
                    kek,
                    key: Secret::new(key.to_vec()),
                    wrapped,
                }
            }
            Err(reason) => {
                tracing::warn!(%recording, %reason, "recording key refused");
                FromKeys::Refused { id, reason }
            }
        },
        ToKeys::Secrets { id, target } => match vault.bound_to(&target) {
            Ok(secrets) => {
                let names: Vec<&str> = secrets.iter().map(|s| s.name.as_str()).collect();
                tracing::info!(%target, names = %names.join(","), "secrets released");
                FromKeys::Secrets { id, secrets }
            }
            Err(reason) => {
                tracing::warn!(%target, %reason, "secrets refused");
                FromKeys::Refused { id, reason }
            }
        },
        ToKeys::TypeSecret { id, target, name } => {
            match vault.take_typeable(&name, &target, now_ms()) {
                Ok(value) => {
                    tracing::info!(%target, %name, "secret released for typing");
                    FromKeys::ProviderKey {
                        id,
                        key: Some(value),
                    }
                }
                Err(reason) => {
                    tracing::info!(%target, %name, %reason, "secret not released for typing");
                    FromKeys::Refused { id, reason }
                }
            }
        }
        ToKeys::VaultExport { id, names } => match vault.export(names.as_deref()) {
            Ok((instance, entries)) => FromKeys::VaultExported {
                id,
                instance,
                entries,
            },
            Err(reason) => {
                tracing::warn!(%reason, "the vault's export refused");
                FromKeys::Refused { id, reason }
            }
        },
        ToKeys::SignClientBuild { id, file, sha256 } => {
            match vault.sign_client_build(&file, &sha256) {
                Ok((key, signature)) => FromKeys::ClientCertificateSigned { id, key, signature },
                // An admin's own build in [client] downloads, unsigned: theirs to sign.
                Err(reason) => FromKeys::Refused { id, reason },
            }
        }
        ToKeys::SignClientCertificate { id, sha256 } => {
            match vault.sign_client_certificate(&sha256) {
                Ok((key, signature)) => FromKeys::ClientCertificateSigned { id, key, signature },
                Err(reason) => {
                    tracing::warn!(%reason, "naming the certificate to the clients refused");
                    FromKeys::Refused { id, reason }
                }
            }
        }
        ToKeys::EdgeKey { id } => match vault.edge_key() {
            Ok(key) => {
                tracing::info!("the edge's sealing key released");
                FromKeys::ProviderKey { id, key: Some(key) }
            }
            Err(reason) => {
                tracing::warn!(%reason, "the edge's sealing key refused");
                FromKeys::Refused { id, reason }
            }
        },
        ToKeys::VaultImport { id, entries } => match vault.import(&entries) {
            Ok(changed) => {
                if !changed.is_empty() {
                    tracing::info!(?changed, "the vault took the other nodes' changes");
                }
                FromKeys::VaultImported { id, changed }
            }
            Err(reason) => {
                tracing::warn!(%reason, "the vault's import refused");
                FromKeys::Refused { id, reason }
            }
        },
        ToKeys::UnbindTarget { id, target } => match vault.unbind_target(&target, now_ms()) {
            Ok(unbound) => {
                tracing::info!(
                    %target,
                    unbound = %unbound.unbound.join(","),
                    removed = %unbound.removed.join(","),
                    "secrets unbound from a removed target"
                );
                FromKeys::TargetUnbound { id, unbound }
            }
            Err(reason) => {
                tracing::warn!(%target, %reason, "unbinding a target's secrets refused");
                FromKeys::Refused { id, reason }
            }
        },
        ToKeys::RenameTarget { id, target, to } => {
            match vault.rename_target(&target, &to, now_ms()) {
                Ok(secrets) => {
                    tracing::info!(
                        %target,
                        %to,
                        secrets = %secrets.join(","),
                        "secrets bound to a renamed target's new name"
                    );
                    FromKeys::TargetRenamed { id, secrets }
                }
                Err(reason) => {
                    tracing::warn!(%target, %to, %reason, "binding a renamed target's secrets refused");
                    FromKeys::Refused { id, reason }
                }
            }
        }
        ToKeys::ListSecrets { id } => match vault.list_info() {
            Ok(secrets) => FromKeys::SecretList { id, secrets },
            Err(reason) => {
                tracing::warn!(%reason, "the vault's list refused");
                FromKeys::Refused { id, reason }
            }
        },
        ToKeys::PutSecret {
            id,
            name,
            targets,
            value,
            precondition,
        } => match vault.put_if(&name, &targets, &value, &precondition, now_ms()) {
            Ok((secret, created)) => {
                tracing::info!(%name, targets = %secret.targets.join(","), created, "secret written");
                FromKeys::SecretPut {
                    id,
                    secret,
                    created,
                }
            }
            Err(why) => {
                tracing::info!(%name, ?why, "secret write refused");
                FromKeys::SecretRefused { id, why }
            }
        },
        ToKeys::RemoveSecret {
            id,
            name,
            precondition,
        } => match vault.remove_if(&name, &precondition) {
            Ok(()) => {
                tracing::info!(%name, "secret removed");
                FromKeys::SecretRemoved { id }
            }
            Err(why) => {
                tracing::info!(%name, ?why, "secret removal refused");
                FromKeys::SecretRefused { id, why }
            }
        },
        ToKeys::ProviderKey { id, name } => match vault.provider_key(&name) {
            Ok(key) => {
                tracing::info!(provider = %name, set = key.is_some(), "provider key released");
                FromKeys::ProviderKey { id, key }
            }
            Err(reason) => {
                tracing::warn!(provider = %name, %reason, "provider key refused");
                FromKeys::Refused { id, reason }
            }
        },
        ToKeys::PutProviderKey { id, name, value } => match vault.put_provider_key(&name, &value) {
            Ok(()) => {
                tracing::info!(provider = %name, "provider key written");
                FromKeys::ProviderKeySet { id }
            }
            Err(reason) => {
                tracing::info!(provider = %name, %reason, "provider key write refused");
                FromKeys::Refused { id, reason }
            }
        },
        ToKeys::RemoveProviderKey { id, name } => match vault.remove_provider_key(&name) {
            Ok(existed) => {
                tracing::info!(provider = %name, existed, "provider key removed");
                FromKeys::ProviderKeyRemoved { id, existed }
            }
            Err(reason) => {
                tracing::warn!(provider = %name, %reason, "provider key removal refused");
                FromKeys::Refused { id, reason }
            }
        },
        ToKeys::MailPassword { id } => match vault.mail_password() {
            Ok(key) => {
                tracing::info!(set = key.is_some(), "mail password released");
                FromKeys::ProviderKey { id, key }
            }
            Err(reason) => {
                tracing::warn!(%reason, "mail password refused");
                FromKeys::Refused { id, reason }
            }
        },
        ToKeys::PutMailPassword { id, value } => match vault.put_mail_password(&value) {
            Ok(()) => {
                tracing::info!("mail password written");
                FromKeys::ProviderKeySet { id }
            }
            Err(reason) => {
                tracing::info!(%reason, "mail password write refused");
                FromKeys::Refused { id, reason }
            }
        },
        ToKeys::RemoveMailPassword { id } => match vault.remove_mail_password() {
            Ok(existed) => {
                tracing::info!(existed, "mail password removed");
                FromKeys::ProviderKeyRemoved { id, existed }
            }
            Err(reason) => {
                tracing::warn!(%reason, "mail password removal refused");
                FromKeys::Refused { id, reason }
            }
        },
        ToKeys::SignPush { id, message } => match vault.sign_push(&message) {
            Ok((public_key, signature)) => FromKeys::PushSigned {
                id,
                public_key,
                signature,
            },
            Err(reason) => {
                tracing::warn!(%reason, "push signing refused");
                FromKeys::Refused { id, reason }
            }
        },
        ToKeys::UserCa { id } => FromKeys::UserCa {
            id,
            public_key: template::public_line(store.public_key()),
        },
        ToKeys::SignUser { id, request } => {
            let signed = template::sign_user(store, &request, now).and_then(|cert| {
                Ok(FromKeys::Signed {
                    id,
                    certificate: template::openssh(&cert)?,
                    serial: cert.serial(),
                    valid_after: cert.valid_after(),
                    valid_before: cert.valid_before(),
                })
            });
            match signed {
                Ok(signed) => {
                    tracing::debug!(key_id = %request.key_id, "signed a user certificate");
                    signed
                }
                Err(reason) => {
                    tracing::info!(key_id = ?request.key_id, %reason, "refused a user certificate");
                    FromKeys::Refused { id, reason }
                }
            }
        }
    }
}

/// Unix seconds now.
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Now in Unix milliseconds: the vault's writes' time.
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::FileKeyStore;
    use crate::vault::FileSecretStore;
    use salsa_ipc::keys::{CertKind, UserCertRequest};
    use salsa_ipc::{IpcHello, NamedSecret, Secret};
    use ssh_key::private::{Ed25519Keypair, KeypairData};
    use ssh_key::{Certificate, HashAlg, PrivateKey};

    fn request(target: &str) -> UserCertRequest {
        let key = PrivateKey::new(
            KeypairData::Ed25519(Ed25519Keypair::from_seed(&[3; 32])),
            "",
        )
        .unwrap();
        UserCertRequest {
            public_key: template::public_line(key.public_key()),
            target: target.into(),
            user: "u".into(),
            kind: CertKind::Agent,
            key_id: "agent:dev/s:s-0123456789abcdef01234567".into(),
            valid_for_s: 60,
        }
    }

    #[tokio::test]
    async fn keys_service_answers_over_its_channel() {
        let state = tempfile::tempdir().unwrap();
        let (store, _) = FileKeyStore::open(state.path()).unwrap();
        let line = store.public_line();
        let fingerprint = store.public_key().fingerprint(HashAlg::Sha256);
        let (edge, theirs) = IpcSocket::pair().unwrap();
        let vault = Arc::new(FileSecretStore::open(state.path()).unwrap());
        let recording = Arc::new(RecordingKey::open_or_create(state.path()).unwrap().0);
        let anchor = Arc::new(AnchorKey::open_or_create(state.path()).unwrap().0);
        let node = Arc::new(NodeKey::open_or_create(state.path()).unwrap().0);
        let service = tokio::spawn(serve(
            IpcSocket::from_owned(theirs).unwrap(),
            Arc::new(store),
            vault.clone(),
            recording.clone(),
            anchor.clone(),
            node.clone(),
        ));
        edge.hello(Channel::Keys).await.unwrap();

        // Three requests at once, answered in order with their ids.
        for request in [
            ToKeys::UserCa { id: 7 },
            ToKeys::SignUser {
                id: 8,
                request: request("dev-ssh"),
            },
            ToKeys::SignUser {
                id: 9,
                request: request("Not A Target"),
            },
        ] {
            edge.send(&request).await.unwrap();
        }
        match edge.recv::<FromKeys>().await.unwrap() {
            Some(FromKeys::UserCa { id: 7, public_key }) => {
                assert_eq!(format!("{public_key} salsa-user-ca"), line);
            }
            other => panic!("{other:?}"),
        }
        match edge.recv::<FromKeys>().await.unwrap() {
            Some(FromKeys::Signed {
                id: 8,
                certificate,
                serial,
                valid_after,
                valid_before,
            }) => {
                let cert = Certificate::from_openssh(&certificate).unwrap();
                assert_eq!(cert.serial(), serial);
                assert_eq!(
                    (cert.valid_after(), cert.valid_before()),
                    (valid_after, valid_before)
                );
                assert_eq!(valid_before - valid_after, 120);
                assert_eq!(cert.valid_principals(), ["dev-ssh/u"]);
                cert.validate([&fingerprint]).unwrap();
            }
            other => panic!("{other:?}"),
        }
        match edge.recv::<FromKeys>().await.unwrap() {
            Some(FromKeys::Refused { id: 9, reason }) => assert!(reason.contains("target")),
            other => panic!("{other:?}"),
        }

        // A recording's data key: made, then opened from its wrap, which another
        // recording's id, or another kek, doesn't open.
        let rec = "s-0123456789abcdef01234567";
        edge.send(&ToKeys::NewRecordingKey {
            id: 10,
            recording: rec.into(),
        })
        .await
        .unwrap();
        let (key, wrapped) = match edge.recv::<FromKeys>().await.unwrap() {
            Some(answer @ FromKeys::RecordingKey { id: 10, .. }) => {
                assert!(!format!("{answer:?}").contains("key:"), "{answer:?}");
                let FromKeys::RecordingKey {
                    kek, key, wrapped, ..
                } = answer
                else {
                    unreachable!()
                };
                assert_eq!(kek, recording.kek());
                assert_eq!((key.expose().len(), wrapped.len()), (32, 60));
                (key, wrapped)
            }
            other => panic!("{other:?}"),
        };
        let open = |id, recording: &str, kek: &str| ToKeys::OpenRecordingKey {
            id,
            recording: recording.into(),
            kek: kek.into(),
            wrapped: wrapped.clone(),
        };
        edge.send(&open(11, rec, recording.kek())).await.unwrap();
        edge.send(&open(12, "s-ffffffffffffffffffffffff", recording.kek()))
            .await
            .unwrap();
        edge.send(&open(13, rec, "rk-0000000000000000"))
            .await
            .unwrap();
        match edge.recv::<FromKeys>().await.unwrap() {
            Some(FromKeys::RecordingKey {
                id: 11,
                key: opened,
                ..
            }) => assert!(opened == key),
            other => panic!("{other:?}"),
        }
        for want in [12, 13] {
            match edge.recv::<FromKeys>().await.unwrap() {
                Some(FromKeys::Refused { id, .. }) => assert_eq!(id, want),
                other => panic!("{other:?}"),
            }
        }

        // An anchor: its message signed by the anchor key, which refuses anything else.
        let mut message = salsa_ipc::keys::ANCHOR_MESSAGE_PREFIX.to_vec();
        message.push(1);
        message.resize(salsa_ipc::keys::ANCHOR_MESSAGE_LEN, 9);
        edge.send(&ToKeys::SignAnchor {
            id: 14,
            message: message.clone(),
        })
        .await
        .unwrap();
        edge.send(&ToKeys::SignAnchor {
            id: 15,
            message: message[1..].to_vec(),
        })
        .await
        .unwrap();
        match edge.recv::<FromKeys>().await.unwrap() {
            Some(FromKeys::AnchorSigned {
                id: 14,
                kid,
                signature,
            }) => {
                assert_eq!(kid, anchor.kid());
                ring::signature::UnparsedPublicKey::new(
                    &ring::signature::ED25519,
                    anchor.public_key(),
                )
                .verify(&message, &signature)
                .unwrap();
            }
            other => panic!("{other:?}"),
        }
        match edge.recv::<FromKeys>().await.unwrap() {
            Some(FromKeys::Refused { id: 15, reason }) => {
                assert_eq!(reason, "not an anchor message")
            }
            other => panic!("{other:?}"),
        }

        // The node key: its public key, and a hello signed, nothing else.
        let hello = salsa_ipc::keys::NodeHello {
            from: "n1".into(),
            to: "n2".into(),
            at_ms: 1,
            nonce: "ab".repeat(16),
            binding: None,
        };
        for request in [
            ToKeys::NodeKey { id: 16 },
            ToKeys::SignHello {
                id: 17,
                message: hello.message(),
            },
            ToKeys::SignHello {
                id: 18,
                message: message.clone(),
            },
        ] {
            edge.send(&request).await.unwrap();
        }
        match edge.recv::<FromKeys>().await.unwrap() {
            Some(FromKeys::NodeKey {
                id: 16,
                kid,
                public_key,
            }) => {
                assert_eq!(kid, node.kid());
                assert_eq!(public_key, node.public_key());
            }
            other => panic!("{other:?}"),
        }
        match edge.recv::<FromKeys>().await.unwrap() {
            Some(FromKeys::HelloSigned {
                id: 17, signature, ..
            }) => {
                ring::signature::UnparsedPublicKey::new(
                    &ring::signature::ED25519,
                    node.public_key(),
                )
                .verify(&hello.message(), &signature)
                .unwrap();
            }
            other => panic!("{other:?}"),
        }
        match edge.recv::<FromKeys>().await.unwrap() {
            Some(FromKeys::Refused { id: 18, reason }) => assert_eq!(reason, "not a hello message"),
            other => panic!("{other:?}"),
        }

        // The anchor key's public key, which checks the anchor log.
        edge.send(&ToKeys::AnchorKey { id: 19 }).await.unwrap();
        match edge.recv::<FromKeys>().await.unwrap() {
            Some(FromKeys::AnchorKey {
                id: 19,
                kid,
                public_key,
            }) => {
                assert_eq!(kid, anchor.kid());
                assert_eq!(public_key, anchor.public_key());
            }
            other => panic!("{other:?}"),
        }

        // Closing the channel ends the service cleanly.
        drop(edge);
        service.await.unwrap().unwrap();

        // A bad message ends it with an error.
        let (edge, theirs) = IpcSocket::pair().unwrap();
        let state = tempfile::tempdir().unwrap();
        let store = Arc::new(FileKeyStore::open(state.path()).unwrap().0);
        let service = tokio::spawn(serve(
            IpcSocket::from_owned(theirs).unwrap(),
            store.clone(),
            vault.clone(),
            recording.clone(),
            anchor.clone(),
            node.clone(),
        ));
        edge.hello(Channel::Keys).await.unwrap();
        // A lone variant tag: SignUser, without its fields.
        edge.send(&IpcHello { ipc_version: 1 }).await.unwrap();
        assert!(service.await.unwrap().is_err());

        // So does another version.
        let (edge, theirs) = IpcSocket::pair().unwrap();
        let service = tokio::spawn(serve(
            IpcSocket::from_owned(theirs).unwrap(),
            store,
            vault,
            recording,
            anchor,
            node,
        ));
        let _ = edge.hello_version(3).await;
        assert!(matches!(
            service.await.unwrap(),
            Err(IpcError::VersionMismatch {
                ours: salsa_ipc::keys::KEYS_IPC_VERSION,
                theirs: 3
            })
        ));
    }

    /// `PutSecret` and `RemoveSecret` under each precondition, through the
    /// channel; the file 0600 with its targets sorted and `updated_at` to the millisecond; each
    /// refusal, with nothing written; no value in an answer's `Debug`.
    #[tokio::test]
    async fn the_keys_process_writes_the_vault_under_a_precondition() {
        use std::os::unix::fs::PermissionsExt;

        use salsa_ipc::keys::{Precondition, SecretInfo, SecretRefusal};

        let state = tempfile::tempdir().unwrap();
        let (store, _) = FileKeyStore::open(state.path()).unwrap();
        let vault = FileSecretStore::open(state.path()).unwrap();
        let (edge, theirs) = IpcSocket::pair().unwrap();
        let recording = RecordingKey::open_or_create(state.path()).unwrap().0;
        let anchor = AnchorKey::open_or_create(state.path()).unwrap().0;
        let node = NodeKey::open_or_create(state.path()).unwrap().0;
        let service = tokio::spawn(serve(
            IpcSocket::from_owned(theirs).unwrap(),
            Arc::new(store),
            Arc::new(vault.clone()),
            Arc::new(recording),
            Arc::new(anchor),
            Arc::new(node),
        ));
        edge.hello(Channel::Keys).await.unwrap();
        let mut next = 0u64;
        let mut ask = async |request: Box<dyn FnOnce(u64) -> ToKeys>| {
            next += 1;
            let request = request(next);
            assert!(!format!("{request:?}").contains("hunter2-"), "{request:?}");
            edge.send(&request).await.unwrap();
            let answer = edge.recv::<FromKeys>().await.unwrap().unwrap();
            assert!(!format!("{answer:?}").contains("hunter2-"), "{answer:?}");
            answer
        };
        let put = |name: &str, targets: &[&str], value: &str, precondition: Precondition| {
            let (name, value) = (name.to_owned(), value.to_owned());
            let targets: Vec<String> = targets.iter().map(|&t| t.to_owned()).collect();
            Box::new(move |id| ToKeys::PutSecret {
                id,
                name,
                targets,
                value: Secret::new(value.into_bytes()),
                precondition,
            }) as Box<dyn FnOnce(u64) -> ToKeys>
        };
        let remove = |name: &str, precondition: Precondition| {
            let name = name.to_owned();
            Box::new(move |id| ToKeys::RemoveSecret {
                id,
                name,
                precondition,
            }) as Box<dyn FnOnce(u64) -> ToKeys>
        };
        let refused = |answer: FromKeys, want: SecretRefusal| match answer {
            FromKeys::SecretRefused { why, .. } => assert_eq!(why, want),
            other => panic!("{other:?}"),
        };
        let path = vault.dir().join("web-pw.json");
        let file = || -> serde_json::Value {
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap()
        };

        // Exists or a tag, for a name that has none: 404, and nothing written.
        refused(
            ask(put("web-pw", &["web"], "hunter2-a", Precondition::Exists)).await,
            SecretRefusal::NotFound,
        );
        refused(
            ask(put(
                "web-pw",
                &["web"],
                "hunter2-a",
                Precondition::Etag("\"x\"".into()),
            ))
            .await,
            SecretRefusal::NotFound,
        );
        assert!(!path.exists());

        // Absent: made, its targets sorted, 0600, to the millisecond.
        let first = match ask(put(
            "web-pw",
            &["web", "db"],
            "hunter2-a",
            Precondition::Absent,
        ))
        .await
        {
            FromKeys::SecretPut {
                secret,
                created: true,
                ..
            } => secret,
            other => panic!("{other:?}"),
        };
        assert_eq!(first.targets, ["db", "web"]);
        let ms = first.updated_at.as_bytes();
        assert_eq!(
            (ms.len(), ms[19], ms[23]),
            (24, b'.', b'Z'),
            "{}",
            first.updated_at
        );
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(file()["value"], "hunter2-a");
        assert_eq!(file()["targets"], serde_json::json!(["db", "web"]));
        assert_eq!(file()["updated_at"], first.updated_at.as_str());

        // Absent again: exists. A stale tag, a weak one: stale. Nothing changes.
        refused(
            ask(put("web-pw", &["web"], "hunter2-b", Precondition::Absent)).await,
            SecretRefusal::Exists,
        );
        let weak = format!("W/{}", first.etag());
        for tag in ["\"00000000000000000000000000000000\"", weak.as_str()] {
            refused(
                ask(put(
                    "web-pw",
                    &["web"],
                    "hunter2-b",
                    Precondition::Etag(tag.into()),
                ))
                .await,
                SecretRefusal::Stale,
            );
        }
        assert_eq!(file()["value"], "hunter2-a");

        // Its tag, then Exists: replaced, each a new updated_at.
        std::thread::sleep(std::time::Duration::from_millis(3));
        let second = match ask(put(
            "web-pw",
            &["web"],
            "hunter2-b",
            Precondition::Etag(first.etag()),
        ))
        .await
        {
            FromKeys::SecretPut {
                secret,
                created: false,
                ..
            } => secret,
            other => panic!("{other:?}"),
        };
        assert_ne!(second.etag(), first.etag());
        assert_eq!(file()["value"], "hunter2-b");
        std::thread::sleep(std::time::Duration::from_millis(3));
        assert!(matches!(
            ask(put("web-pw", &["web"], "hunter2-c", Precondition::Exists)).await,
            FromKeys::SecretPut { created: false, .. }
        ));

        // The vault's own rules: Invalid, naming no value.
        match ask(put("web-pw", &["web"], "two\nlines", Precondition::Exists)).await {
            FromKeys::SecretRefused {
                why: SecretRefusal::Invalid(why),
                ..
            } => assert!(
                why.contains("8 to 1024 bytes") && !why.contains("lines"),
                "{why}"
            ),
            other => panic!("{other:?}"),
        }
        refused(
            ask(put("web-pw", &[], "hunter2-d", Precondition::Exists)).await,
            SecretRefusal::Invalid("the secret web-pw must be bound to 1 to 64 targets".into()),
        );

        // The list: names, targets and times, never a value.
        let listed = match ask(Box::new(|id| ToKeys::ListSecrets { id })).await {
            FromKeys::SecretList { secrets, .. } => secrets,
            other => panic!("{other:?}"),
        };
        assert_eq!(listed.len(), 1);
        let current: SecretInfo = listed[0].clone();
        assert_eq!(
            (current.name.as_str(), current.targets.as_slice()),
            ("web-pw", &["web".to_owned()][..])
        );

        // Removed: a stale tag and Absent refused; the tag removes it; then 404.
        refused(
            ask(remove("web-pw", Precondition::Etag(second.etag()))).await,
            SecretRefusal::Stale,
        );
        refused(
            ask(remove("web-pw", Precondition::Absent)).await,
            SecretRefusal::Exists,
        );
        assert!(path.exists());
        assert!(matches!(
            ask(remove("web-pw", Precondition::Etag(current.etag()))).await,
            FromKeys::SecretRemoved { .. }
        ));
        assert!(!path.exists());
        refused(
            ask(remove("web-pw", Precondition::Exists)).await,
            SecretRefusal::NotFound,
        );
        // No temporary file is left beside the vault's files: nothing but the providers' keys'
        // directory (Agents in the app) and the mail password's,
        // the vault's own, which hold nothing either.
        let mut left: Vec<_> = std::fs::read_dir(vault.dir())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        left.sort();
        assert_eq!(left, [crate::vault::MAIL_DIR, crate::vault::PROVIDERS_DIR]);
        let mail = vault.dir().join(crate::vault::MAIL_DIR);
        assert_eq!(std::fs::read_dir(mail).unwrap().count(), 0);
        let providers = vault.dir().join(crate::vault::PROVIDERS_DIR);
        assert_eq!(std::fs::read_dir(providers).unwrap().count(), 0);
        drop(edge);
        service.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn keys_service_releases_bound_secrets() {
        let state = tempfile::tempdir().unwrap();
        let (store, _) = FileKeyStore::open(state.path()).unwrap();
        let vault = FileSecretStore::open(state.path()).unwrap();
        let set = |name: &str, targets: &[&str], value: &str| {
            let targets: Vec<String> = targets.iter().map(|&t| t.to_owned()).collect();
            vault
                .set(
                    name,
                    &targets,
                    &Secret::new(value.into()),
                    false,
                    1_793_880_000,
                )
                .unwrap();
        };
        set("zz-last", &["dev-ssh"], "zz-last-value");
        set("dev-sudo", &["dev-ssh", "web"], "dev-sudo-value");
        set("web-only", &["web"], "web-only-value");
        let (edge, theirs) = IpcSocket::pair().unwrap();
        let recording = RecordingKey::open_or_create(state.path()).unwrap().0;
        let anchor = AnchorKey::open_or_create(state.path()).unwrap().0;
        let node = NodeKey::open_or_create(state.path()).unwrap().0;
        let service = tokio::spawn(serve(
            IpcSocket::from_owned(theirs).unwrap(),
            Arc::new(store),
            Arc::new(vault.clone()),
            Arc::new(recording),
            Arc::new(anchor),
            Arc::new(node),
        ));
        edge.hello(Channel::Keys).await.unwrap();

        // The target's bound secrets, in order, and an empty list for a target with none.
        let ask = |id: u64, target: &str| ToKeys::Secrets {
            id,
            target: target.into(),
        };
        let named = |name: &str, value: &str| NamedSecret {
            name: name.into(),
            value: Secret::new(value.into()),
        };
        edge.send(&ask(1, "dev-ssh")).await.unwrap();
        edge.send(&ask(2, "nothing-here")).await.unwrap();
        match edge.recv::<FromKeys>().await.unwrap() {
            Some(FromKeys::Secrets { id: 1, secrets }) => assert_eq!(
                secrets,
                [
                    named("dev-sudo", "dev-sudo-value"),
                    named("zz-last", "zz-last-value")
                ]
            ),
            other => panic!("{other:?}"),
        }
        match edge.recv::<FromKeys>().await.unwrap() {
            Some(FromKeys::Secrets { id: 2, secrets }) => assert!(secrets.is_empty()),
            other => panic!("{other:?}"),
        }

        // Each request reads the vault anew: a file made 0644 between two requests refuses the
        // second, naming the path and never a value.
        edge.send(&ask(3, "web")).await.unwrap();
        match edge.recv::<FromKeys>().await.unwrap() {
            Some(FromKeys::Secrets { id: 3, secrets }) => assert_eq!(
                secrets,
                [
                    named("dev-sudo", "dev-sudo-value"),
                    named("web-only", "web-only-value")
                ]
            ),
            other => panic!("{other:?}"),
        }
        let file = vault.dir().join("web-only.json");
        std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o644))
            .unwrap();
        edge.send(&ask(4, "web")).await.unwrap();
        match edge.recv::<FromKeys>().await.unwrap() {
            Some(FromKeys::Refused { id: 4, reason }) => {
                assert!(reason.contains(&file.display().to_string()), "{reason}");
                assert!(reason.contains("chmod 600"), "{reason}");
                assert!(!reason.contains("-value"), "{reason}");
            }
            other => panic!("{other:?}"),
        }
        drop(edge);
        service.await.unwrap().unwrap();
    }

    /// The service on a new channel, and the edge's end of it as a raw socket.
    fn serving(
        state: &std::path::Path,
    ) -> (
        tokio::task::JoinHandle<Result<(), IpcError>>,
        std::os::fd::OwnedFd,
    ) {
        let (store, _) = FileKeyStore::open(state).unwrap();
        let (edge, theirs) = salsa_ipc::raw_pair().unwrap();
        let service = tokio::spawn(serve(
            IpcSocket::from_owned(theirs).unwrap(),
            Arc::new(store),
            Arc::new(FileSecretStore::open(state).unwrap()),
            Arc::new(RecordingKey::open_or_create(state).unwrap().0),
            Arc::new(AnchorKey::open_or_create(state).unwrap().0),
            Arc::new(NodeKey::open_or_create(state).unwrap().0),
        ));
        (service, edge)
    }

    // An edge killed with an answer unread: its end closes with data in its queue, which the
    // kernel reports to this end as a reset. That is the edge's exit, as a plain close is, and
    // not the keys process's failure.
    #[tokio::test]
    async fn an_edge_gone_with_an_answer_unread_closed_the_channel() {
        use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
        use std::os::fd::AsFd;
        let state = tempfile::tempdir().unwrap();
        let (service, edge) = serving(state.path());
        // A second handle on the edge's end, to see the answer arrive without reading it.
        let watch = edge.try_clone().unwrap();
        let edge = IpcSocket::from_owned(edge).unwrap();
        // The hellos are read: the answer is the next thing to arrive.
        edge.hello(Channel::Keys).await.unwrap();
        edge.send(&ToKeys::UserCa { id: 1 }).await.unwrap();
        let watch = tokio::task::spawn_blocking(move || {
            let mut fds = [PollFd::new(watch.as_fd(), PollFlags::POLLIN)];
            let ready = poll(&mut fds, PollTimeout::from(10_000u16)).unwrap();
            let arrived = fds[0]
                .revents()
                .is_some_and(|r| r.contains(PollFlags::POLLIN));
            assert!(ready == 1 && arrived, "no answer within 10 s");
            watch
        })
        .await
        .unwrap();
        drop(watch);
        drop(edge);
        service.await.unwrap().unwrap();
    }

    // An edge killed before its answer is sent: the request is still read, and the answer finds
    // the socket closed.
    #[tokio::test]
    async fn an_edge_gone_before_its_answer_closed_the_channel() {
        let state = tempfile::tempdir().unwrap();
        let (service, edge) = serving(state.path());
        let edge = IpcSocket::from_owned(edge).unwrap();
        edge.hello(Channel::Keys).await.unwrap();
        // On this one thread the service runs only when this task waits: after the drop.
        edge.send(&ToKeys::UserCa { id: 1 }).await.unwrap();
        drop(edge);
        service.await.unwrap().unwrap();
    }

    #[test]
    fn only_a_closed_end_is_the_edge_gone() {
        use std::io::{Error, ErrorKind};
        assert!(edge_gone(&IpcError::Closed));
        assert!(edge_gone(&Error::from(ErrorKind::ConnectionReset).into()));
        assert!(edge_gone(&Error::from(ErrorKind::BrokenPipe).into()));
        assert!(!edge_gone(&Error::from(ErrorKind::PermissionDenied).into()));
        assert!(!edge_gone(&IpcError::Malformed("x")));
        assert!(!edge_gone(&IpcError::VersionMismatch {
            ours: 1,
            theirs: 2
        }));
    }
}
