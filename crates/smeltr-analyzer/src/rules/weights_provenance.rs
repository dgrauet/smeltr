//! Weights that did not end up where they should: layers that ran with the
//! random weights of their constructor (ltx-2-mlx #244) and models that were
//! given weights and never ran, while another instance did (ltx-2-mlx #220). The Python sidecar decides
//! both (`smeltr._weights`); neither shows in timings or memory.

use crate::finding::{Category, EvidenceRef, Finding, Severity};
use crate::rule::Rule;
use smeltr_core::event::{Event, InitialLayers, Payload};
use smeltr_core::fmt::binary_bytes;

/// Below this, an unused model is not worth a warning.
const MIN_UNUSED_BYTES: u64 = 100 * 1024 * 1024;

pub struct InitialWeightsExecutedRule;

impl Rule for InitialWeightsExecutedRule {
    fn name(&self) -> &'static str {
        "initial-weights-executed"
    }

    fn check(&self, events: &[Event]) -> Vec<Finding> {
        events
            .iter()
            .filter_map(|ev| match &ev.payload {
                Payload::InitialWeightsExecuted { root_class, layers } => {
                    Some(initial_weights(ev, root_class, layers))
                }
                _ => None,
            })
            .collect()
    }
}

fn initial_weights(ev: &Event, root_class: &str, layers: &[InitialLayers]) -> Finding {
    let instances: u64 = layers.iter().map(|l| l.instances).sum();
    let params: u64 = layers.iter().map(|l| l.params).sum();
    let mut detail = String::from(
        "These layers ran with the weights their constructor created: nothing replaced \
         them, while the program does load weights from files. Usual causes: a weights file \
         that was not found and skipped, a renamed module, a non-strict load. The output is \
         wrong, without any error.\n\nLayers:",
    );
    for l in layers {
        detail.push_str(&format!(
            "\n  {}  \u{d7}{}  ({} parameters)",
            l.class_name, l.instances, l.params
        ));
    }
    Finding::new(
        Severity::Warning,
        Category::ContributingFactor,
        format!(
            "{root_class} ran {instances} layer(s) with their initial weights ({params} parameters)"
        ),
    )
    .with_detail(detail)
    .with_evidence(EvidenceRef {
        seq: ev.seq,
        ts_mono_ns: ev.ts_mono_ns,
        description: format!("InitialWeightsExecuted root_class={root_class}"),
    })
}

pub struct UnusedModuleWeightsRule;

impl Rule for UnusedModuleWeightsRule {
    fn name(&self) -> &'static str {
        "unused-module-weights"
    }

    fn check(&self, events: &[Event]) -> Vec<Finding> {
        events
            .iter()
            .filter_map(|ev| match &ev.payload {
                Payload::ModuleWeightsUnused {
                    class_name, bytes, ..
                } if *bytes >= MIN_UNUSED_BYTES => Some(
                    Finding::new(
                        Severity::Warning,
                        Category::ContributingFactor,
                        format!(
                            "{class_name} was given {} of weights and never ran",
                            binary_bytes(*bytes)
                        ),
                    )
                    .with_detail(
                        "Neither this model nor any of its layers was called before it was \
                         released or the program ended, but another instance of the class ran. \
                         Check that the code uses the model it has just loaded, not a reference \
                         to the previous one; otherwise the load is wasted.",
                    )
                    .with_evidence(EvidenceRef {
                        seq: ev.seq,
                        ts_mono_ns: ev.ts_mono_ns,
                        description: format!(
                            "ModuleWeightsUnused class_name={class_name} bytes={bytes}"
                        ),
                    }),
                ),
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::test_helpers::ev;
    use smeltr_core::event::Source;

    fn layers(class_name: &str, instances: u64, params: u64) -> InitialLayers {
        InitialLayers {
            class_name: class_name.into(),
            instances,
            params,
        }
    }

    #[test]
    fn initial_weights_name_the_model_and_total_its_layers() {
        let events = [ev(
            7,
            Source::PythonSidecar,
            Payload::InitialWeightsExecuted {
                root_class: "LatentUpsampler".into(),
                layers: vec![
                    layers("Conv3d", 18, 116_793_984),
                    layers("GroupNorm", 17, 17_408),
                ],
            },
        )];
        let f = InitialWeightsExecutedRule.check(&events);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].severity, Severity::Warning);
        assert_eq!(
            f[0].title,
            "LatentUpsampler ran 35 layer(s) with their initial weights (116811392 parameters)"
        );
        assert!(f[0]
            .detail
            .contains("Conv3d  \u{d7}18  (116793984 parameters)"));
        assert_eq!(f[0].evidence[0].seq, 7);
    }

    fn unused(bytes: u64) -> Vec<Finding> {
        UnusedModuleWeightsRule.check(&[ev(
            7,
            Source::PythonSidecar,
            Payload::ModuleWeightsUnused {
                class_name: "LTXModel".into(),
                bytes,
                t_loaded_ns: 1,
            },
        )])
    }

    #[test]
    fn unused_model_is_reported_with_its_size() {
        let f = unused(11_319_040_512);
        assert_eq!(f.len(), 1);
        assert_eq!(
            f[0].title,
            "LTXModel was given 10.54 GiB of weights and never ran"
        );
    }

    #[test]
    fn small_unused_models_are_ignored() {
        assert!(unused(MIN_UNUSED_BYTES - 1).is_empty());
        assert_eq!(unused(MIN_UNUSED_BYTES).len(), 1);
    }

    #[test]
    fn registered_in_all_rules() {
        let names: Vec<_> = crate::rule::all_rules().iter().map(|r| r.name()).collect();
        assert!(names.contains(&"initial-weights-executed"));
        assert!(names.contains(&"unused-module-weights"));
    }
}
