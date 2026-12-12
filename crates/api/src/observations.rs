//! Checks shared by admission, reconciliation and the Web API.
use crate::{RequestContext, TrainingAnchors};
use k8s_openapi::jiff::Timestamp;
use std::collections::BTreeSet;

fn graph_identifier(value: &str) -> bool {
    (1..=63).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

impl TrainingAnchors {
    /// Validate the half-open range and select exactly one observation source.
    /// The materializer resolves actual graph roles and coverage in the pinned snapshot.
    pub fn validate(&self) -> Result<(), &'static str> {
        let parse = |s: &str| {
            s.parse::<Timestamp>()
                .ok()
                .and_then(|t| i64::try_from(t.as_nanosecond()).ok())
                .ok_or("start and end must be timestamps representable in nanoseconds")
        };
        if parse(&self.start)? >= parse(&self.end)? {
            return Err("start must precede end");
        }
        match (&self.step, &self.event) {
            (Some(step), None) => {
                let (count, unit) =
                    step.split_at(step.bytes().take_while(u8::is_ascii_digit).count());
                if !matches!(unit, "m" | "h" | "d" | "mo")
                    || !count.parse::<u32>().is_ok_and(|n| n > 0)
                {
                    return Err("step must be a positive interval in m, h, d or mo");
                }
            }
            (None, Some(event)) => {
                if !graph_identifier(&event.table)
                    || !graph_identifier(&event.entity_relation)
                    || event.entity_relation.ends_with("__reverse")
                {
                    return Err(
                        "event requires a graph table alias and a named forward entityRelation",
                    );
                }
            }
            _ => return Err("set exactly one of step or event"),
        }
        Ok(())
    }
}

impl RequestContext {
    /// Check the endpoint limits before passing them to a model server.
    pub fn validate(&self) -> Result<(), &'static str> {
        if !(1..=16).contains(&self.tables.len()) {
            return Err("tables must contain 1 to 16 entries");
        }
        let mut aliases = BTreeSet::new();
        for table in &self.tables {
            if !graph_identifier(&table.alias) || !aliases.insert(&table.alias) {
                return Err("tables must have distinct, valid graph aliases");
            }
            if !(1..=1024).contains(&table.max_rows) {
                return Err("maxRows must be between 1 and 1024");
            }
        }
        if !(1..=1_048_576).contains(&self.max_bytes) {
            return Err("maxBytes must be between 1 and 1048576");
        }
        if self
            .max_staleness_seconds
            .is_some_and(|age| age > 2_592_000)
        {
            return Err("maxStalenessSeconds must not exceed 2592000");
        }
        Ok(())
    }
}
