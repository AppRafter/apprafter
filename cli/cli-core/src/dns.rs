// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Shared DNS-1123 label validation.
//!
//! Kubernetes object names, namespaces, Argo CD Applications, and
//! SourceCredential/RepoCreds secrets all follow RFC 1123 label rules:
//! 1..=63 ASCII lowercase alphanumeric characters or `-`, starting and
//! ending with an ASCII lowercase alphanumeric character.

/// Returns `true` when `name` is a valid lowercase RFC 1123 DNS label (`1..=63`
/// chars `[a-z0-9-]`, no leading or trailing `-`).
pub fn is_valid_dns_1123_label(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-')
}

#[cfg(test)]
mod tests {
    use super::is_valid_dns_1123_label;

    #[test]
    fn dns_1123_label_accepts_valid_shapes_and_63_chars() {
        assert!(is_valid_dns_1123_label("a"));
        assert!(is_valid_dns_1123_label("a-9"));
        assert!(is_valid_dns_1123_label("my-app"));
        assert!(is_valid_dns_1123_label(&"a".repeat(63)));
    }

    #[test]
    fn dns_1123_label_rejects_invalid_shapes_and_64_chars() {
        assert!(!is_valid_dns_1123_label(""));
        assert!(!is_valid_dns_1123_label(&"a".repeat(64)));
        assert!(!is_valid_dns_1123_label(&"a".repeat(65)));
        assert!(!is_valid_dns_1123_label("-leading"));
        assert!(!is_valid_dns_1123_label("trailing-"));
        assert!(!is_valid_dns_1123_label("MyApp"));
        assert!(!is_valid_dns_1123_label("my_app"));
        assert!(!is_valid_dns_1123_label("a.b"));
    }
}
