//! The supervisor ⇄ GPU encode broker channel ([`Channel::Broker`](crate::Channel::Broker)): the
//! broker's fd 3. The supervisor starts one broker for the GPU when the
//! config has `[gpu]`, and hands it people's desktop sessions: each `Attach` carries the
//! session's two channels, which the broker then serves as `salsa encode` serves its fds 3 and 4
//! ([`crate::encode`], [`crate::picture`]). The broker parses nothing else.

use serde::{Deserialize, Serialize};

use crate::Message;

/// The supervisor ⇄ broker channel's version. Version 2
/// added `FromBroker::Usage`.
pub const BROKER_IPC_VERSION: u32 = 2;

/// Supervisor → broker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToBroker {
    /// Encode desktop session `session` (`^s-[0-9a-f]{24}$`). Two fds: the session's encode
    /// channel to the edge, then its picture channel to its `salsa frame`.
    Attach { session: String },
    /// Drop `session` now: close its channels, give back its surfaces.
    Detach { session: String },
    /// Exit 0.
    Shutdown,
}

/// Broker → supervisor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FromBroker {
    /// The backend and the device loaded: it serves sessions from now on. `preset` is NVENC's
    /// (`p1` to `p7`), None on the software stand-in.
    Ready {
        backend: String,
        device: u32,
        name: String,
        driver: String,
        preset: Option<String>,
    },
    /// It can't serve; it exits 1 after this.
    Unavailable {
        reason: String,
    },
    Attached {
        session: String,
    },
    /// Its two fds are closed; the session gets its own salsa encode.
    Refused {
        session: String,
        reason: String,
    },
    /// The session has gone from the broker: `failed` is None after Shutdown, the end of its
    /// edge socket or a Detach; the detail of a bad memfd or an encoder error otherwise.
    Detached {
        session: String,
        failed: Option<String>,
    },
    /// What the GPU is doing, as NVML reads it: sent every few seconds by a broker on NVENC that
    /// could load NVML.
    Usage(GpuUsage),
}

/// A GPU's use, from NVML: the whole device's, every process's encodes included. A field NVML
/// couldn't read is None.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuUsage {
    /// The encoder's busy share of NVML's last sampling period, in percent.
    pub encoder_percent: Option<u32>,
    /// The device memory in use, and all of it, in bytes.
    pub memory_used: Option<u64>,
    pub memory_total: Option<u64>,
    /// The NVENC sessions open on the device, their mean frames per second and mean latency in
    /// microseconds.
    pub encoder_sessions: Option<u32>,
    pub encoder_fps: Option<u32>,
    pub encoder_latency_us: Option<u32>,
}

impl Message for ToBroker {
    fn fds(&self) -> usize {
        match self {
            Self::Attach { .. } => 2,
            Self::Detach { .. } | Self::Shutdown => 0,
        }
    }
}

impl Message for FromBroker {}

/// Whether `session` is a session id as the edge makes them (`^s-[0-9a-f]{24}$`).
pub use crate::control::valid_session_id as valid_session;

#[cfg(test)]
mod tests {
    use std::os::fd::AsFd;

    use super::*;
    use crate::{Channel, IpcSocket};

    #[tokio::test]
    async fn broker_messages_roundtrip() {
        assert_eq!(BROKER_IPC_VERSION, 2);
        assert_eq!(Channel::Broker.version(), BROKER_IPC_VERSION);
        let (sup, theirs) = IpcSocket::pair().unwrap();
        let broker = IpcSocket::from_owned(theirs).unwrap();
        let session = "s-0123456789abcdef01234567".to_string();
        assert!(valid_session(&session));
        for bad in [
            "s-0123",
            "x-0123456789abcdef01234567",
            "s-0123456789ABCDEF01234567",
        ] {
            assert!(!valid_session(bad), "{bad}");
        }

        // Attach carries the session's two channels: the encode channel, then the picture's.
        let (encode, encode_peer) = IpcSocket::pair().unwrap();
        let (picture, picture_peer) = IpcSocket::pair().unwrap();
        let attach = ToBroker::Attach {
            session: session.clone(),
        };
        assert_eq!(attach.fds(), 2);
        sup.send_fds(&attach, &[encode_peer.as_fd(), picture_peer.as_fd()])
            .await
            .unwrap();
        let (m, mut fds) = broker.recv_fds::<ToBroker>().await.unwrap().unwrap();
        assert_eq!(m, attach);
        assert_eq!(fds.len(), 2);
        // Each fd is the end it says: a message on each arrives at its pair.
        let picture_end = IpcSocket::from_owned(fds.pop().unwrap()).unwrap();
        let encode_end = IpcSocket::from_owned(fds.pop().unwrap()).unwrap();
        encode_end.send(&ToBroker::Shutdown).await.unwrap();
        assert_eq!(
            encode.recv::<ToBroker>().await.unwrap(),
            Some(ToBroker::Shutdown)
        );
        picture_end
            .send(&ToBroker::Detach {
                session: session.clone(),
            })
            .await
            .unwrap();
        assert!(matches!(
            picture.recv::<ToBroker>().await.unwrap(),
            Some(ToBroker::Detach { .. })
        ));

        for m in [
            ToBroker::Detach {
                session: session.clone(),
            },
            ToBroker::Shutdown,
        ] {
            assert_eq!(m.fds(), 0);
            sup.send(&m).await.unwrap();
            assert_eq!(broker.recv::<ToBroker>().await.unwrap(), Some(m));
        }
        for m in [
            FromBroker::Ready {
                backend: "nvenc".into(),
                device: 0,
                name: "NVIDIA L4".into(),
                driver: "580.95.05".into(),
                preset: Some("p1".into()),
            },
            FromBroker::Ready {
                backend: "software".into(),
                device: 15,
                name: "software".into(),
                driver: "openh264".into(),
                preset: None,
            },
            FromBroker::Unavailable {
                reason: "no NVIDIA driver: libcuda.so.1".into(),
            },
            FromBroker::Attached {
                session: session.clone(),
            },
            FromBroker::Refused {
                session: session.clone(),
                reason: "already attached".into(),
            },
            FromBroker::Detached {
                session: session.clone(),
                failed: None,
            },
            FromBroker::Detached {
                session: session.clone(),
                failed: Some("encoder failed".into()),
            },
        ] {
            broker.send(&m).await.unwrap();
            assert_eq!(sup.recv::<FromBroker>().await.unwrap(), Some(m));
        }
    }
}
