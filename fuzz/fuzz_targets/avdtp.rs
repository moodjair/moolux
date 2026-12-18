#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| moolux_fuzz::avdtp(data));
