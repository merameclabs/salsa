//! `salsa encode`'s low-delay CBR on H.264 with OpenH264: `codecs/cbr.rs`'s tests.

const CODEC: salsa_ipc::encode::VideoCodec = salsa_ipc::encode::VideoCodec::H264;

include!("codecs/cbr.rs");
