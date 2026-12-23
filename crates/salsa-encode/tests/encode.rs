//! `salsa encode`, in-process, making AV1 with libaom: `codecs/encode.rs`'s tests.

const CODEC: salsa_ipc::encode::VideoCodec = salsa_ipc::encode::VideoCodec::Av1;

include!("codecs/encode.rs");
