//! Concurrent ChatGPT requests reserve their estimated cold input before sending.
//! A completed request returns the cached portion to the same turn's allowance.

use std::sync::{Arc, Mutex};

#[derive(Clone, Debug)]
pub struct InputBudget {
    limit: u64,
    used: Arc<Mutex<u64>>,
}

#[derive(Debug)]
pub struct BudgetExceeded(String);

impl std::fmt::Display for BudgetExceeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for BudgetExceeded {}

impl InputBudget {
    pub fn new(limit: u64) -> Self {
        Self {
            limit,
            used: Default::default(),
        }
    }

    pub fn reserve(&self, estimate: u64) -> anyhow::Result<()> {
        if self.limit == 0 {
            return Ok(());
        }
        let mut used = self.used.lock().unwrap_or_else(|e| e.into_inner());
        if estimate > self.limit.saturating_sub(*used) {
            return Err(BudgetExceeded(format!(
                "Stopped before another ChatGPT request. This turn has used or reserved {used} of {} uncached input tokens. The next request could use about {estimate}. Check /usage or adjust chatgpt_turn_budget.",
                self.limit
            )).into());
        }
        *used += estimate;
        Ok(())
    }

    // Leave the reservation in place when a stream is cancelled or usage is missing.
    pub fn settle(&self, estimate: u64, usage: super::Usage) {
        if self.limit != 0 && usage.context() > 0 {
            let mut used = self.used.lock().unwrap_or_else(|e| e.into_inner());
            *used = used
                .saturating_sub(estimate)
                .saturating_add(usage.input_tokens);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn children_reserve_together_and_pay_only_uncached_input() {
        let parent = InputBudget::new(100);
        let child = parent.clone();
        child.reserve(80).unwrap();
        assert!(parent.reserve(21).is_err());
        child.settle(
            80,
            super::super::Usage {
                input_tokens: 10,
                cache_read_tokens: 70,
                ..Default::default()
            },
        );
        parent.reserve(90).unwrap();
        parent.settle(90, Default::default());
        assert!(child.reserve(1).is_err());
        assert!(InputBudget::new(0).reserve(u64::MAX).is_ok());
    }
}
