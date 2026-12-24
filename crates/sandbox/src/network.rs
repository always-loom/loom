//! Decoupled network permission policy separate from filesystem [`SandboxPolicy`].
//!
//! Important enforcement caveat:
//! - On Linux, Landlock enforces **port-based** rules (`BindTcp`/`ConnectTcp` on
//!   ABI 4–9; plus UDP on ABI 10+). Domain/hostname filtering is **not**
//!   enforced by Landlock itself and requires a higher-level proxy/broker.
//! - On macOS Seatbelt and Windows AppContainer, network is blocked by default
//!   and per-call/per-port grants must never escalate filesystem policy to `Full`.

use nonius_platform::os::Os;

/// Network access policy, intentionally decoupled from filesystem [`crate::SandboxPolicy`].
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub enum NetworkPolicy {
    /// Block all outbound and inbound network access (default).
    #[default]
    Deny,
    /// Permit network access for a single approved call only.
    AllowOnce,
    /// Permit connections only to the specified TCP/UDP ports.
    ///
    /// Note: Landlock enforces port-based limits only; this does **not** perform
    /// DNS/domain-name filtering.
    AllowPorts(Vec<u16>),
    /// Permit network access for the lifetime of the current session.
    ///
    /// Filesystem sandboxing remains unchanged (does **not** imply `SandboxPolicy::Full`).
    AllowSession,
}

impl NetworkPolicy {
    /// Returns `true` when this policy denies network access by default.
    pub fn is_deny(&self) -> bool {
        matches!(self, Self::Deny)
    }

    /// Returns `true` when `port` is explicitly permitted without prompting.
    pub fn allows_port(&self, port: u16) -> bool {
        match self {
            Self::Deny | Self::AllowOnce => false,
            Self::AllowPorts(ports) => ports.contains(&port),
            Self::AllowSession => true,
        }
    }

    /// Returns a human-readable description including enforcement scope limits.
    pub fn summary(&self) -> String {
        match self {
            Self::Deny => "network denied (default)".into(),
            Self::AllowOnce => "network allowed once (filesystem sandbox unchanged)".into(),
            Self::AllowPorts(ports) => format!(
                "network allowed on ports {:?} (port-based only; no domain filtering)",
                ports
            ),
            Self::AllowSession => {
                "network allowed for session (filesystem sandbox unchanged)".into()
            }
        }
    }
}

/// Honest OS-level network enforcement capability summary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NetworkCapability {
    pub os: Os,
    pub enforces_port_limits: bool,
    pub enforces_udp_limits: bool,
    pub enforces_domain_filtering: bool,
    pub summary: String,
}

impl NetworkCapability {
    /// Describe the network enforcement capability on `os`.
    pub fn for_os(os: Os) -> Self {
        match os {
            Os::Linux => {
                #[cfg(target_os = "linux")]
                {
                    let summary = crate::linux::capability_summary();
                    let tcp_supported = crate::linux::network_restriction_supported();
                    let udp_supported = summary.contains("TCP+UDP");
                    Self {
                        os,
                        enforces_port_limits: tcp_supported,
                        enforces_udp_limits: udp_supported,
                        enforces_domain_filtering: false,
                        summary: format!(
                            "{summary} (port-based only; no domain filtering)"
                        ),
                    }
                }
                #[cfg(not(target_os = "linux"))]
                {
                    Self {
                        os,
                        enforces_port_limits: false,
                        enforces_udp_limits: false,
                        enforces_domain_filtering: false,
                        summary: "Landlock capability probe is only available on Linux (no domain filtering)".into(),
                    }
                }
            }
            Os::Macos => Self {
                os,
                enforces_port_limits: false,
                enforces_udp_limits: false,
                enforces_domain_filtering: false,
                summary: "macOS Seatbelt profile denies network access globally (no per-port filtering; no domain filtering)".into(),
            },
            Os::Windows => Self {
                os,
                enforces_port_limits: false,
                enforces_udp_limits: false,
                enforces_domain_filtering: false,
                summary: "Windows AppContainer blocks network capabilities by default (no domain filtering)".into(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_network_policy_is_deny() {
        let policy = NetworkPolicy::default();
        assert!(policy.is_deny());
        assert!(!policy.allows_port(443));
    }

    #[test]
    fn allow_ports_matches_only_listed_ports_and_documents_limit() {
        let policy = NetworkPolicy::AllowPorts(vec![80, 443]);
        assert!(policy.allows_port(443));
        assert!(!policy.allows_port(22));
        assert!(policy.summary().contains("no domain filtering"));
    }

    #[test]
    fn capability_never_claims_domain_filtering() {
        for os in [Os::Linux, Os::Macos, Os::Windows] {
            let cap = NetworkCapability::for_os(os);
            assert!(!cap.enforces_domain_filtering);
            assert!(cap.summary.contains("no domain filtering"));
        }
    }
}
