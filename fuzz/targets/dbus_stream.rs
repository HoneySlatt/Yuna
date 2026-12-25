//! What a bus sends on a connection, whole and in pieces: the authentication, then messages.
#![no_main]

libfuzzer_sys::fuzz_target!(|bytes: &[u8]| yuna::dbus_fuzzing::stream(bytes));
