//! Server-derived job priority class, shared by Embedded and Distributed.
//!
//! The class comes from the job's operation on the server. No request field
//! sets it, so a client cannot raise its own work above a seed.
//!
//! @tag:jobs-persistence

use serde::Deserialize;
use serde::Serialize;

/// How a job ranks when resources are tight.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PriorityClass {
    /// Produces data other jobs consume, such as the actor catalog seed.
    Upstream,
    /// Consumes an upstream job's output, such as the actor search index.
    Downstream,
    /// Runs for a person waiting on the result, such as Tools or a brief.
    Interactive,
}

impl PriorityClass {
    /// The class of a job operation, or `None` when the operation has none.
    #[must_use]
    pub fn for_operation(operation: &str) -> Option<Self> {
        match operation {
            "actor_seed" | "seed_actors" => Some(Self::Upstream),
            "index_actor_catalog" | "actor_reindex" => Some(Self::Downstream),
            "manual_tool" => Some(Self::Interactive),
            op if op.starts_with("intel_brief") || op.starts_with("insight") => {
                Some(Self::Interactive)
            }
            _ => None,
        }
    }

    /// The wire name of the class.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Upstream => "upstream",
            Self::Downstream => "downstream",
            Self::Interactive => "interactive",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PriorityClass;

    #[test]
    fn class_follows_the_operation() {
        let cases = [
            ("actor_seed", Some(PriorityClass::Upstream)),
            ("seed_actors", Some(PriorityClass::Upstream)),
            ("index_actor_catalog", Some(PriorityClass::Downstream)),
            ("actor_reindex", Some(PriorityClass::Downstream)),
            ("manual_tool", Some(PriorityClass::Interactive)),
            ("intel_brief_claims", Some(PriorityClass::Interactive)),
            ("insight_refresh", Some(PriorityClass::Interactive)),
            ("atlas_cycle", None),
            ("", None),
            ("Actor_Seed", None),
        ];
        for (operation, expected) in cases {
            assert_eq!(
                PriorityClass::for_operation(operation),
                expected,
                "{operation}"
            );
        }
    }

    #[test]
    fn wire_name_matches_serde() {
        for class in [
            PriorityClass::Upstream,
            PriorityClass::Downstream,
            PriorityClass::Interactive,
        ] {
            assert_eq!(
                serde_json::to_value(class).expect("serialize"),
                serde_json::Value::String(class.as_str().to_owned())
            );
        }
    }
}
