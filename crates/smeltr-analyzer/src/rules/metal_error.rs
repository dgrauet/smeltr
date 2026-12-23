//! Names failed Metal command buffers and elevates the failures that explain
//! a crash (watchdog, timeout, out of memory) to RootCause.
//!
//! Two numberings exist. `NSError.code` is Apple's public
//! `MTLCommandBufferError`; the driver's own reason (`kIOGPU…`) only appears
//! in the error text, and is more precise: the watchdog that protects the
//! display is reported as public code 1, "internal". The text wins when it is
//! recorded, then the code is read in the table of its own domain.

use crate::finding::{Category, EvidenceRef, Finding, Severity};
use crate::rule::Rule;
use smeltr_core::event::{Event, Payload};

const DRIVER_PREFIX: &str = "kIOGPUCommandBufferCallbackError";

pub struct MetalErrorRule;

impl Rule for MetalErrorRule {
    fn name(&self) -> &'static str {
        "metal_error"
    }

    fn check(&self, events: &[Event]) -> Vec<Finding> {
        let mut out = Vec::new();
        for ev in events {
            if let Payload::MetalCbCompleted {
                cb_id,
                error_code: Some(c),
                error_domain,
                error_message,
                ..
            } = &ev.payload
            {
                if *c == 0 {
                    continue;
                }
                let domain = error_domain.as_deref();
                let name = error_message
                    .as_deref()
                    .and_then(driver_name)
                    .unwrap_or_else(|| name_by_code(*c, domain));
                let (severity, category) = if explains_a_crash(name) {
                    (Severity::Critical, Category::RootCause)
                } else {
                    (Severity::Warning, Category::ContributingFactor)
                };
                let domain = domain.unwrap_or("?");
                let title = format!(
                    "Metal command buffer #{cb_id} failed: {name} (code={c}, domain={domain})"
                );
                let evidence = EvidenceRef {
                    seq: ev.seq,
                    ts_mono_ns: ev.ts_mono_ns,
                    description: format!("MetalCbCompleted cb_id={cb_id} error_code={c}"),
                };
                out.push(
                    Finding::new(severity, category, title)
                        .with_detail(detail(name, error_message.as_deref()))
                        .with_evidence(evidence),
                );
            }
        }
        out
    }
}

/// The `kIOGPU…` name inside an error text such as
/// `Impacting Interactivity (0000000e:kIOGPUCommandBufferCallbackErrorImpactingInteractivity)`.
fn driver_name(message: &str) -> Option<&str> {
    let name = &message[message.find(DRIVER_PREFIX)?..];
    let end = name
        .find(|c: char| !c.is_ascii_alphanumeric())
        .unwrap_or(name.len());
    Some(&name[..end])
}

fn name_by_code(code: i64, domain: Option<&str>) -> &'static str {
    if domain == Some("MTLCommandBufferErrorDomain") {
        // MTLCommandBuffer.h
        return match code {
            1 => "MTLCommandBufferErrorInternal",
            2 => "MTLCommandBufferErrorTimeout",
            3 => "MTLCommandBufferErrorPageFault",
            4 => "MTLCommandBufferErrorAccessRevoked",
            7 => "MTLCommandBufferErrorNotPermitted",
            8 => "MTLCommandBufferErrorOutOfMemory",
            9 => "MTLCommandBufferErrorInvalidResource",
            10 => "MTLCommandBufferErrorMemoryless",
            11 => "MTLCommandBufferErrorDeviceRemoved",
            12 => "MTLCommandBufferErrorStackOverflow",
            _ => "MTLCommandBufferErrorUnknown",
        };
    }
    // Driver codes, as printed in the error text.
    match code {
        2 => "kIOGPUCommandBufferCallbackErrorTimeout",
        3 => "kIOGPUCommandBufferCallbackErrorPageFault",
        4 => "kIOGPUCommandBufferCallbackErrorSubmissionsIgnored",
        5 => "kIOGPUCommandBufferCallbackErrorInnocentVictim",
        8 => "kIOGPUCommandBufferCallbackErrorOutOfMemory",
        14 => "kIOGPUCommandBufferCallbackErrorImpactingInteractivity",
        _ => "kIOGPUCommandBufferCallbackErrorUnknown",
    }
}

/// `Internal` counts: without the text, it is what the watchdog looks like.
fn explains_a_crash(name: &str) -> bool {
    [
        "ImpactingInteractivity",
        "Timeout",
        "OutOfMemory",
        "ErrorInternal",
    ]
    .iter()
    .any(|reason| name.ends_with(reason))
}

fn detail(name: &str, message: Option<&str>) -> String {
    let mut text = message
        .map(|m| format!("Metal says: {m}"))
        .unwrap_or_default();
    let advice = if name.ends_with("ImpactingInteractivity") {
        "macOS stopped the GPU work because it kept the display waiting. Submit shorter \
         command buffers (evaluate more often, tile), or start the process with \
         AGX_RELAX_CDM_CTXSTORE_TIMEOUT=1, which relaxes this watchdog (undocumented by \
         Apple; the display may stutter)."
    } else if name == "MTLCommandBufferErrorInternal" && message.is_none() {
        "Metal reports the GPU watchdog (\"Impacting Interactivity\") under this code. The \
         recording has no error text to tell: record again with this version of smeltr."
    } else {
        return text;
    };
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(advice);
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::test_helpers::ev;
    use smeltr_core::event::Source;

    fn failed(code: i64, domain: &str, message: Option<&str>) -> Event {
        ev(
            100,
            Source::MetalHook,
            Payload::MetalCbCompleted {
                cb_id: 42,
                queue_id: 1,
                status: 5,
                error_code: Some(code),
                error_domain: Some(domain.into()),
                error_message: message.map(Into::into),
                in_flight_ns: 9_000_000_000,
            },
        )
    }

    const PUBLIC: &str = "MTLCommandBufferErrorDomain";

    /// What macOS 27.3 reports when it stops a render (ltx-desktop-macos #20):
    /// public code 1, the driver's reason only in the text.
    #[test]
    fn watchdog_is_named_from_the_message_not_the_public_code() {
        let f = MetalErrorRule.check(&[failed(
            1,
            PUBLIC,
            Some("Impacting Interactivity (0000000e:kIOGPUCommandBufferCallbackErrorImpactingInteractivity)"),
        )]);
        assert_eq!(f[0].category, Category::RootCause);
        assert!(f[0]
            .title
            .contains("kIOGPUCommandBufferCallbackErrorImpactingInteractivity"));
        assert!(!f[0].title.contains("Timeout"), "{}", f[0].title);
        assert!(f[0].detail.contains("AGX_RELAX_CDM_CTXSTORE_TIMEOUT=1"));
    }

    #[test]
    fn public_codes_use_the_public_names() {
        for (code, name, category) in [
            (1, "MTLCommandBufferErrorInternal", Category::RootCause),
            (2, "MTLCommandBufferErrorTimeout", Category::RootCause),
            (
                3,
                "MTLCommandBufferErrorPageFault",
                Category::ContributingFactor,
            ),
            (8, "MTLCommandBufferErrorOutOfMemory", Category::RootCause),
            (
                9,
                "MTLCommandBufferErrorInvalidResource",
                Category::ContributingFactor,
            ),
            (
                77,
                "MTLCommandBufferErrorUnknown",
                Category::ContributingFactor,
            ),
        ] {
            let f = MetalErrorRule.check(&[failed(code, PUBLIC, None)]);
            assert!(f[0].title.contains(name), "code {code}: {}", f[0].title);
            assert_eq!(f[0].category, category, "code {code}");
        }
    }

    #[test]
    fn out_of_memory_in_the_message_is_a_root_cause() {
        let f = MetalErrorRule.check(&[failed(
            8,
            PUBLIC,
            Some("Insufficient Memory (00000008:kIOGPUCommandBufferCallbackErrorOutOfMemory)"),
        )]);
        assert_eq!(f[0].category, Category::RootCause);
        assert!(f[0]
            .title
            .contains("kIOGPUCommandBufferCallbackErrorOutOfMemory"));
        assert!(!f[0].detail.contains("AGX_RELAX"), "{}", f[0].detail);
    }

    /// Buffers killed because another one failed are not the cause.
    #[test]
    fn collateral_failures_are_not_root_causes() {
        for reason in ["InnocentVictim", "SubmissionsIgnored"] {
            let msg = format!("Ignored (00000004:kIOGPUCommandBufferCallbackError{reason})");
            let f = MetalErrorRule.check(&[failed(1, PUBLIC, Some(&msg))]);
            assert_eq!(f[0].category, Category::ContributingFactor, "{reason}");
        }
    }

    #[test]
    fn a_message_without_a_driver_name_falls_back_to_the_code_and_is_shown() {
        let f = MetalErrorRule.check(&[failed(2, PUBLIC, Some("something new"))]);
        assert!(f[0].title.contains("MTLCommandBufferErrorTimeout"));
        assert!(f[0].detail.contains("something new"));
    }

    #[test]
    fn impacting_interactivity_is_root_cause() {
        let events = vec![ev(
            100,
            Source::MetalHook,
            Payload::MetalCbCompleted {
                cb_id: 42,
                queue_id: 1,
                status: 4,
                error_code: Some(14),
                error_domain: Some("IOGPU".into()),
                error_message: None,
                in_flight_ns: 9_000_000_000,
            },
        )];
        let findings = MetalErrorRule.check(&events);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].category, Category::RootCause);
        assert!(findings[0].title.contains("ImpactingInteractivity"));
    }

    #[test]
    fn non_watchdog_code_is_contributing() {
        let events = vec![ev(
            100,
            Source::MetalHook,
            Payload::MetalCbCompleted {
                cb_id: 1,
                queue_id: 1,
                status: 4,
                error_code: Some(3),
                error_domain: Some("IOGPU".into()),
                error_message: None,
                in_flight_ns: 100,
            },
        )];
        let findings = MetalErrorRule.check(&events);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].category, Category::ContributingFactor);
    }

    #[test]
    fn zero_error_produces_no_finding() {
        let events = vec![ev(
            100,
            Source::MetalHook,
            Payload::MetalCbCompleted {
                cb_id: 1,
                queue_id: 1,
                status: 4,
                error_code: Some(0),
                error_domain: None,
                error_message: None,
                in_flight_ns: 1,
            },
        )];
        assert!(MetalErrorRule.check(&events).is_empty());
    }
}
