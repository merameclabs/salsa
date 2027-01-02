#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| salsa_fuzz::rdpdr(data));
