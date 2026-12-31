// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The one boundary between the clock the operator computes with and the
//! clock Kubernetes' typed objects carry.
//!
//! The operator does its time arithmetic in `jiff` 1.x (lease staleness,
//! grace windows, status/annotation timestamps it formats itself). Since
//! k8s-openapi 0.28 wraps `jiff` 0.2.x in `metav1::Time` and
//! `metav1::MicroTime`, the conversion between the two crate versions happens
//! HERE and only here — at the moment a value goes into, or comes out of, a
//! Kubernetes type.
//!
//! What these conversions must never do is change a byte on the wire. The
//! apiserver parses `MicroTime` with Go's `RFC3339Micro`
//! (`2006-01-02T15:04:05.000000Z07:00`), whose fixed `.000000` rejects a
//! value without exactly six fractional digits, so a formatter that dropped
//! zero fractions would turn every Lease renewal that lands on a whole second
//! into a 400. The tests below pin the exact strings `metav1::Time` and
//! `metav1::MicroTime` write on the wire.

use jiff::Timestamp;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{MicroTime, Time};
use k8s_openapi::jiff::Timestamp as K8sTimestamp;

/// `jiff` 1.x → `k8s-openapi`'s `jiff` 0.2.x, nanosecond-exact.
pub fn to_timestamp(t: Timestamp) -> K8sTimestamp {
    let (secs, nanos) = (t.as_second(), t.subsec_nanosecond());
    K8sTimestamp::new(secs, nanos).unwrap_or(if secs < 0 {
        K8sTimestamp::MIN
    } else {
        K8sTimestamp::MAX
    })
}

/// `k8s-openapi`'s `jiff` 0.2.x → `jiff` 1.x, nanosecond-exact.
pub fn from_timestamp(t: K8sTimestamp) -> Timestamp {
    let (secs, nanos) = (t.as_second(), t.subsec_nanosecond());
    Timestamp::new(secs, nanos).unwrap_or(if secs < 0 {
        Timestamp::MIN
    } else {
        Timestamp::MAX
    })
}

/// A `metav1.Time` (whole seconds on the wire) for `t`.
pub fn time(t: Timestamp) -> Time {
    Time(to_timestamp(t))
}

/// A `metav1.MicroTime` (six fractional digits on the wire) for `t`.
pub fn micro_time(t: Timestamp) -> MicroTime {
    MicroTime(to_timestamp(t))
}

/// The instant a `metav1.Time` carries.
pub fn from_time(t: &Time) -> Timestamp {
    from_timestamp(t.0)
}

/// The instant a `metav1.MicroTime` carries.
pub fn from_micro_time(t: &MicroTime) -> Timestamp {
    from_timestamp(t.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn utc(s: &str) -> Timestamp {
        s.parse().expect("test instant is RFC 3339")
    }

    /// The exact JSON string a value serializes to.
    fn wire<T: serde::Serialize>(v: &T) -> String {
        match serde_json::to_value(v).expect("serializes") {
            Value::String(s) => s,
            other => panic!("expected a JSON string, got {other}"),
        }
    }

    // -----------------------------------------------------------------
    // Pinned wire strings. These are the literal bytes the apiserver sees.
    // -----------------------------------------------------------------

    #[test]
    fn time_writes_whole_seconds_truncating_the_fraction() {
        // metav1.Time is RFC 3339 at second precision; the fraction is
        // TRUNCATED (.999999999 does not round up into the next second).
        let t = utc("2026-09-22T17:53:31.999999999Z");
        assert_eq!(wire(&time(t)), "2026-09-22T17:53:31Z");
    }

    #[test]
    fn micro_time_writes_exactly_six_fractional_digits_truncating() {
        let t = utc("2026-09-22T17:53:31.123456789Z");
        assert_eq!(wire(&micro_time(t)), "2026-09-22T17:53:31.123456Z");
    }

    #[test]
    fn a_whole_second_micro_time_still_writes_six_zero_digits() {
        // The case a "%.f"-style formatter gets wrong: it would write
        // "…:31Z", which the apiserver's RFC3339Micro parse rejects. A Lease
        // renewal lands on a whole second whenever the clock does.
        let t = utc("2026-09-22T17:53:31Z");
        assert_eq!(wire(&micro_time(t)), "2026-09-22T17:53:31.000000Z");
        let t = utc("2026-09-22T17:53:31.000000999Z");
        assert_eq!(wire(&micro_time(t)), "2026-09-22T17:53:31.000000Z");
    }

    #[test]
    fn non_utc_inputs_are_written_in_utc_with_a_z_suffix() {
        let t: Timestamp = "2026-09-22T20:53:31.5+03:00".parse().unwrap();
        assert_eq!(wire(&time(t)), "2026-09-22T17:53:31Z");
        assert_eq!(wire(&micro_time(t)), "2026-09-22T17:53:31.500000Z");
    }

    /// Byte-identity with the RFC 3339 second/microsecond UTC formats the
    /// apiserver expects, over a 5000-instant deterministic walk.
    #[test]
    fn every_instant_serializes_byte_identically_to_rfc3339_utc() {
        // A deterministic LCG walk over 1970..2200 with arbitrary nanos,
        // plus the edges a formatter tends to get wrong.
        let mut seed: u64 = 0x2545_F491_4F6C_DD1D;
        let mut instants = vec![
            utc("1970-01-01T00:00:00Z"),
            utc("1999-12-31T23:59:59.999999999Z"),
            utc("2000-02-29T00:00:00.000001Z"),
            utc("2038-01-19T03:14:07.999999Z"),
            utc("2038-01-19T03:14:08Z"),
            utc("2262-04-11T23:47:16.854775807Z"), // i64-nanosecond ceiling
            utc("9999-12-30T22:00:00.999999999Z"), // jiff's ceiling
        ];
        for _ in 0..5000 {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let secs = ((seed >> 11) % 7_258_118_400) as i64; // 1970 .. 2200
            let nanos = (seed % 1_000_000_000) as i32;
            // Every tenth instant is a whole second: the zero-fraction path.
            let nanos = if seed.is_multiple_of(10) { 0 } else { nanos };
            instants.push(Timestamp::new(secs, nanos).unwrap());
        }
        for t in instants {
            let secs_fmt = t.strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
            let micros = t.subsec_nanosecond() / 1_000;
            let micros_fmt = format!("{}.{micros:06}Z", t.strftime("%Y-%m-%dT%H:%M:%S"));
            assert_eq!(
                wire(&time(t)),
                secs_fmt,
                "metav1.Time wire bytes changed for {t:?}"
            );
            assert_eq!(
                wire(&micro_time(t)),
                micros_fmt,
                "metav1.MicroTime wire bytes changed for {t:?}"
            );
        }
    }

    // -----------------------------------------------------------------
    // Round trips: what the apiserver sends back reads as the same instant
    // and re-serializes to the same bytes.
    // -----------------------------------------------------------------

    #[test]
    fn an_apiserver_micro_time_round_trips_to_the_same_bytes() {
        let raw = json!("2026-09-22T17:53:31.123456Z");
        let mt: MicroTime = serde_json::from_value(raw.clone()).expect("apiserver MicroTime");
        assert_eq!(from_micro_time(&mt), utc("2026-09-22T17:53:31.123456Z"));
        assert_eq!(serde_json::to_value(&mt).unwrap(), raw);
        assert_eq!(
            serde_json::to_value(micro_time(from_micro_time(&mt))).unwrap(),
            raw
        );
    }

    #[test]
    fn an_apiserver_time_round_trips_to_the_same_bytes() {
        let raw = json!("2026-09-22T17:53:31Z");
        let t: Time = serde_json::from_value(raw.clone()).expect("apiserver Time");
        assert_eq!(from_time(&t), utc("2026-09-22T17:53:31Z"));
        assert_eq!(serde_json::to_value(&t).unwrap(), raw);
        assert_eq!(serde_json::to_value(time(from_time(&t))).unwrap(), raw);
    }

    #[test]
    fn jiff_1_to_k8s_jiff_and_back_is_nanosecond_exact() {
        for s in [
            "2026-09-22T17:53:31.123456789Z",
            "1970-01-01T00:00:00Z",
            "1969-12-31T23:59:59.5Z", // pre-epoch: negative sub-second nanos
            "1900-01-01T00:00:00.000000001Z",
        ] {
            let t = utc(s);
            assert_eq!(from_timestamp(to_timestamp(t)), t, "{s}");
        }
    }

    #[test]
    fn min_and_max_round_trip_without_panicking() {
        assert_eq!(to_timestamp(Timestamp::MAX), K8sTimestamp::MAX);
        assert_eq!(from_timestamp(K8sTimestamp::MAX), Timestamp::MAX);
        assert_eq!(to_timestamp(Timestamp::MIN), K8sTimestamp::MIN);
        assert_eq!(from_timestamp(K8sTimestamp::MIN), Timestamp::MIN);
    }
}
