//! Windows path policy; full OS isolation is not yet available.

use crate::policy::SandboxPolicy;
use std::path::Path;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SandboxAvailability {
    PathPolicyOnly,
    DisabledByPolicy,
}

pub fn availability(policy: SandboxPolicy) -> SandboxAvailability {
    if policy == SandboxPolicy::Full {
        SandboxAvailability::DisabledByPolicy
    } else {
        SandboxAvailability::PathPolicyOnly
    }
}

pub fn path_is_within(root: &Path, candidate: &Path) -> bool {
    let root = root.to_string_lossy();
    let candidate = candidate.to_string_lossy();
    let mut root_components = root
        .split(['/', '\\'])
        .filter(|component| !component.is_empty());
    let candidate_components = candidate
        .split(['/', '\\'])
        .filter(|component| !component.is_empty());
    let mut candidate_components = candidate_components;
    loop {
        match root_components.next() {
            Some(root_component) => {
                let Some(candidate_component) = candidate_components.next() else {
                    return false;
                };
                if !root_component.eq_ignore_ascii_case(candidate_component) {
                    return false;
                }
            }
            None => return true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_path_comparison_is_component_based_and_case_insensitive() {
        assert!(path_is_within(
            Path::new(r"C:\Work\Project"),
            Path::new(r"c:\work\project\src\main.rs")
        ));
        assert!(!path_is_within(
            Path::new(r"C:\Work\Project"),
            Path::new(r"C:\Work\Project-old\main.rs")
        ));
    }
}
