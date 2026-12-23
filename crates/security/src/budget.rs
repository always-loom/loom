//! Cost limit validation and decisions based on estimates.

use nonius_protocol::{NoniusError, Result};

#[derive(Clone, Copy, Debug)]
pub struct CostLimit(f64);

impl CostLimit {
    pub fn new(usd: f64) -> Result<Self> {
        if !usd.is_finite() || usd <= 0.0 {
            return Err(NoniusError::Config(
                "security.max_session_cost_usd must be finite and greater than zero".into(),
            ));
        }
        Ok(Self(usd))
    }

    pub fn allows(self, spent: f64, estimate: f64) -> bool {
        spent.is_finite()
            && estimate.is_finite()
            && spent >= 0.0
            && estimate >= 0.0
            && spent < self.0
            && spent + estimate <= self.0
    }

    pub fn usd(self) -> f64 {
        self.0
    }
}
