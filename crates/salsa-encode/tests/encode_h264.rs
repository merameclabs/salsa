//! `salsa encode`, in-process, making H.264 with OpenH264: `codecs/encode.rs`'s tests.

const CODEC: salsa_ipc::encode::VideoCodec = salsa_ipc::encode::VideoCodec::H264;

include!("codecs/encode.rs");
