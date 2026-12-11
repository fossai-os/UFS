//! Identifiers. All are random UUIDs, serialized as strings without dashes.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;
use uuid::Uuid;

macro_rules! id_type {
    ($(#[$m:meta])* $name:ident) => {
        $(#[$m])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub Uuid);

        impl $name {
            pub fn random() -> Self { $name(Uuid::new_v4()) }
            pub fn as_bytes(&self) -> &[u8; 16] { self.0.as_bytes() }
            /// 32 lowercase hex characters.
            pub fn to_hex(&self) -> String { self.0.simple().to_string() }
            /// First 8 hex characters, for logs and file names.
            pub fn short(&self) -> String { self.to_hex()[..8].to_string() }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(&self.to_hex()) }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({})", stringify!($name), self.short())
            }
        }

        impl FromStr for $name {
            type Err = uuid::Error;
            fn from_str(s: &str) -> Result<Self, Self::Err> { Uuid::parse_str(s).map($name) }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { s.serialize_str(&self.to_hex()) }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = String::deserialize(d)?;
                s.parse().map_err(serde::de::Error::custom)
            }
        }
    };
}

id_type!(
    /// Identifies a vault (one UFS storage).
    VaultId
);
id_type!(
    /// Identifies one installation of UFS on one computer.
    DeviceId
);
id_type!(
    /// Identifies a synchronized folder inside a vault.
    FolderId
);
id_type!(
    /// Identifies a question to the user (conflict, first connection, mass deletion…).
    QuestionId
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_roundtrip() {
        let d = DeviceId::random();
        let s = serde_json::to_string(&d).unwrap();
        assert_eq!(s.len(), 34);
        assert_eq!(serde_json::from_str::<DeviceId>(&s).unwrap(), d);
        assert_eq!(d.to_string().parse::<DeviceId>().unwrap(), d);
        assert_eq!(d.short().len(), 8);
    }
}
