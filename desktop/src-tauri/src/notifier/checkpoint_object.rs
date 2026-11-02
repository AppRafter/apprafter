// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The checkpoint codecs' shared private root guard (WI-754): one
//! `Object<T>` newtype, moved verbatim from the approval codec's WI-747
//! inline adapter, that every private checkpoint codec wraps its incoming
//! V1 root DTO in.
//!
//! Serde's derived struct decode silently accepts a positional array as an
//! alternate representation of a struct; this guard demands a map. It
//! forwards [`MapAccess`][serde::de::MapAccess] directly to the DTO — duplicate keys are
//! never normalized away and unknown fields stay refused by the child's own
//! attributes — while its `Serialize` impl is `#[serde(transparent)]`, so
//! every canonical writer byte is unchanged. The items are `pub(super)`:
//! only the parent codec that includes this file by path sees them, and
//! nothing new rides the public wire.

use serde::{Deserialize, Deserializer, Serialize};

/// Require named objects, not serde's alternate positional struct arrays.
/// MapAccess is forwarded directly: duplicate keys must not be normalized away.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub(super) struct Object<T>(pub(super) T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for ObjectVisitor<T> {
            type Value = Object<T>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a named JSON object")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> Result<Self::Value, A::Error> {
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Object)
            }
        }
        deserializer.deserialize_map(ObjectVisitor(std::marker::PhantomData))
    }
}
