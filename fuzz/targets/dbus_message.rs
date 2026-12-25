//! One D-Bus message, as a program or a bus of an agent's seat sends it.
#![no_main]

libfuzzer_sys::fuzz_target!(|bytes: &[u8]| yuna::dbus_fuzzing::message(bytes));
