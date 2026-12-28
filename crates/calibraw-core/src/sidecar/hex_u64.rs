//! `#[serde(with = "hex_u64")]` for 64-bit ids and fingerprints, stored as 16
//! hexadecimal digits: JSON tools that read numbers as doubles keep a string
//! intact.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serializer};

pub(super) fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(&format_args!("{value:016x}"))
}

pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    let digits = String::deserialize(deserializer)?;
    u64::from_str_radix(&digits, 16).map_err(|_| D::Error::custom("expected 16 hexadecimal digits"))
}
