//! `salsa encode`'s low-delay CBR on AV1 with libaom: `codecs/cbr.rs`'s tests.

const CODEC: salsa_ipc::encode::VideoCodec = salsa_ipc::encode::VideoCodec::Av1;

include!("codecs/cbr.rs");
