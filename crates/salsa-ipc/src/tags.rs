//! A variant's tag on the wire, by its name, for the tests' stand-ins in other languages.

use std::fmt;

use serde::de::{self, DeserializeOwned, Deserializer, Visitor};

/// The byte that starts an encoded `T` of the variant `name`: the variant's index in `T`'s
/// declaration, which postcard writes first (a varint, one byte below 128). A datagram carries
/// it after its flags byte, so a stand-in adapter written in Python matches `d[1] == tag`.
///
/// Stand-ins take the tags they match from here, not as literals, so that they follow the enum:
/// `tag::<ToAdapter>("OpenExec")`. Nothing has to be built to ask, as encoding a message would.
///
/// # Panics
///
/// When `T` isn't an enum, has no variant `name`, or the variant's tag takes more than a byte:
/// a test that asks for a renamed or removed variant fails, by name.
pub fn tag<T: DeserializeOwned>(name: &str) -> u8 {
    let variants = match T::deserialize(Variants) {
        Err(Probe::Variants(variants)) => variants,
        Err(Probe::Other(e)) => panic!("{}: {e}", std::any::type_name::<T>()),
        Ok(_) => unreachable!("Variants deserializes nothing"),
    };
    let index = variants.iter().position(|v| *v == name).unwrap_or_else(|| {
        panic!(
            "{} has no variant {name}: {variants:?}",
            std::any::type_name::<T>()
        )
    });
    u8::try_from(index)
        .ok()
        .filter(|i| *i < 0x80)
        .unwrap_or_else(|| panic!("{name}'s tag {index} takes more than one byte"))
}

/// A deserializer that only learns an enum's variants: serde's derive hands them, in their
/// order, to `deserialize_enum`, and every other request is refused.
struct Variants;

#[derive(Debug)]
enum Probe {
    Variants(&'static [&'static str]),
    Other(String),
}

impl fmt::Display for Probe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Variants(v) => write!(f, "an enum of {v:?}"),
            Self::Other(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for Probe {}

impl de::Error for Probe {
    fn custom<E: fmt::Display>(e: E) -> Self {
        Self::Other(e.to_string())
    }
}

impl<'de> Deserializer<'de> for Variants {
    type Error = Probe;

    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Probe> {
        Err(Probe::Other("not an enum".into()))
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        variants: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, Probe> {
        Err(Probe::Variants(variants))
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option
        unit unit_struct newtype_struct seq tuple tuple_struct map struct identifier ignored_any
    }
}

#[cfg(test)]
mod tests {
    use super::tag;
    use crate::broker::{FromBroker, ToBroker};
    use crate::{FromAdapter, ToAdapter, encode};

    /// The tag is the first byte of the variant's encoding.
    #[test]
    fn tags_are_the_encodings_first_byte() {
        let first = |m: &ToAdapter| encode(m).unwrap()[0];
        assert_eq!(tag::<ToAdapter>("Shutdown"), first(&ToAdapter::Shutdown));
        assert_eq!(tag::<ToAdapter>("NewEpoch"), first(&ToAdapter::NewEpoch));
        assert_eq!(
            tag::<ToAdapter>("Kill"),
            first(&ToAdapter::Kill {
                id: 1,
                jobs: Vec::new(),
                grace_ms: 0
            })
        );
        assert_eq!(
            tag::<FromAdapter>("Opened"),
            encode(&FromAdapter::Opened).unwrap()[0]
        );
        assert_eq!(
            tag::<FromAdapter>("Running"),
            encode(&FromAdapter::Running { count: 1 }).unwrap()[0]
        );
        assert_eq!(
            tag::<ToBroker>("Shutdown"),
            encode(&ToBroker::Shutdown).unwrap()[0]
        );
        assert_eq!(
            tag::<FromBroker>("Unavailable"),
            encode(&FromBroker::Unavailable {
                reason: String::new()
            })
            .unwrap()[0]
        );
    }

    #[test]
    #[should_panic(expected = "has no variant Gone")]
    fn an_unknown_variant_fails_by_name() {
        tag::<ToAdapter>("Gone");
    }

    #[test]
    #[should_panic(expected = "not an enum")]
    fn a_struct_is_no_enum() {
        tag::<crate::SshTarget>("host");
    }
}
