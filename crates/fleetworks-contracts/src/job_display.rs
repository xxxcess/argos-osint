const MAX_NAME_WORDS: usize = 4;
const MAX_NAME_BYTES: usize = 120;

/// Format a job's public display name while preserving its operation and identity.
#[must_use]
pub fn job_display_name(operation: &str, title: &str) -> String {
    let name = match operation {
        "actor_seed" | "seed_actors" => "Seed Actor Catalog",
        "index_actor_catalog" => "Build Actor Search Index",
        "actor_reindex" => "Rebuild Actor Search Index",
        "classifier_train" => "Train Actor Classifier",
        "classifier_activate" => "Activate Actor Classifier",
        "classifier_calibrate" => "Calibrate Actor Classifier",
        "classifier_learn" => "Update Actor Classifier",
        _ => "",
    };
    if !name.is_empty() {
        return name.to_owned();
    }

    let title = short_name(title);
    if !title.is_empty() {
        return title;
    }

    let operation = operation.replace('_', " ");
    let name = short_name(&operation);
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return "Workstation Job".into();
    };
    let name: String = first.to_uppercase().chain(chars).collect();
    name[..name.floor_char_boundary(MAX_NAME_BYTES)].to_owned()
}

/// Returns the whole percentage of recorded work, rounded down. A zero total
/// or a completed count above the total cannot support a percentage.
#[must_use]
pub fn progress_percentage(done: u64, total: u64) -> Option<u8> {
    if total == 0 || done > total {
        return None;
    }
    Some((u128::from(done) * 100 / u128::from(total)) as u8)
}

fn short_name(name: &str) -> String {
    let name = name
        .split_whitespace()
        .filter(|word| !word.chars().any(char::is_control))
        .take(MAX_NAME_WORDS)
        .collect::<Vec<_>>()
        .join(" ");
    name[..name.floor_char_boundary(MAX_NAME_BYTES)]
        .trim_end()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_descriptive_and_bounded() {
        assert_eq!(job_display_name("actor_seed", "Seed"), "Seed Actor Catalog");
        assert_eq!(
            job_display_name("index_actor_catalog", "Index"),
            "Build Actor Search Index"
        );
        assert_eq!(
            job_display_name("older_operation", "Local job for actor catalog"),
            "Local job for actor"
        );
        assert_eq!(
            job_display_name("reconcile_pending_items", ""),
            "Reconcile pending items"
        );
        assert!(job_display_name("unknown", &"日本語".repeat(100)).len() <= MAX_NAME_BYTES);
    }
}
