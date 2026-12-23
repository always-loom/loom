//! Usage tracking and cost estimation based on model catalog prices.

use crate::store::{timestamp_now, Result, SessionError, SessionStore, UsageRecord};
use nonius_models::Catalog;
use nonius_protocol::TokenUsage;
use nonius_security::budget::CostLimit;
use rusqlite::{params, OptionalExtension, Row, TransactionBehavior};

use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub struct ModelCost {
    pub model: String,
    pub usage: TokenUsage,
    pub records: usize,
    pub estimated_usd: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionCost {
    pub usage: TokenUsage,
    pub records: usize,
    /// `None` if the price of any model is unknown.
    pub estimated_usd: Option<f64>,
    pub by_model: Vec<ModelCost>,
}

impl SessionCost {
    pub fn format_report(&self, label: &str) -> String {
        let usd = self
            .estimated_usd
            .map_or_else(|| "unknown".into(), |value| format!("${value:.4}"));
        let mut lines = vec![format!(
            "{label} ({} turn(s)): in {} / out {} tokens, cache read {} / write {}, estimated cost {}.",
            self.records,
            self.usage.input_tokens,
            self.usage.output_tokens,
            self.usage.cache_read_tokens,
            self.usage.cache_write_tokens,
            usd,
        )];
        for model in &self.by_model {
            let model_usd = model
                .estimated_usd
                .map_or_else(|| "unknown".into(), |value| format!("${value:.4}"));
            lines.push(format!(
                "  - {} ({} turn(s)): in {} / out {} tokens, cache {}/{}, {}",
                model.model,
                model.records,
                model.usage.input_tokens,
                model.usage.output_tokens,
                model.usage.cache_read_tokens,
                model.usage.cache_write_tokens,
                model_usd,
            ));
        }
        lines.join("\n")
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CostReservation {
    id: i64,
    pub estimated_usd: f64,
}

impl SessionStore {
    pub fn record_usage(
        &mut self,
        session_id: &str,
        model: Option<&str>,
        usage: TokenUsage,
    ) -> Result<UsageRecord> {
        self.record_usage_with_reservation(session_id, model, usage, None)
    }

    /// Confirmed costs atomically replace the reservation. The difference remains
    /// reserved if the stream ends before final usage is available.
    pub fn record_usage_with_reservation(
        &mut self,
        session_id: &str,
        model: Option<&str>,
        usage: TokenUsage,
        reservation: Option<(CostReservation, f64)>,
    ) -> Result<UsageRecord> {
        if model.is_some_and(|model| model.trim().is_empty()) {
            return Err(SessionError::InvalidInput(
                "usage model ID must not be empty".into(),
            ));
        }
        let created_at = timestamp_now()?;
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "INSERT INTO usage(
                session_id, model, input_tokens, output_tokens, cache_read_tokens,
                cache_write_tokens, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                session_id,
                model,
                usage.input_tokens,
                usage.output_tokens,
                usage.cache_read_tokens,
                usage.cache_write_tokens,
                created_at,
            ],
        )?;
        if let Some((reservation, remaining)) = reservation {
            if !remaining.is_finite() || remaining < 0.0 || remaining > reservation.estimated_usd {
                return Err(SessionError::InvalidInput(
                    "invalid remaining budget reservation".into(),
                ));
            }
            let changed = if remaining == 0.0 {
                transaction.execute(
                    "DELETE FROM budget_reservations WHERE id = ?1",
                    [reservation.id],
                )?
            } else {
                transaction.execute(
                    "UPDATE budget_reservations SET estimated_usd = ?1 WHERE id = ?2",
                    params![remaining, reservation.id],
                )?
            };
            if changed != 1 {
                return Err(SessionError::InvalidInput(
                    "budget reservation is unavailable".into(),
                ));
            }
        }
        let id = transaction.last_insert_rowid();
        transaction.execute(
            "UPDATE sessions SET updated_at = ?1 WHERE id = ?2",
            params![created_at, session_id],
        )?;
        transaction.commit()?;

        Ok(UsageRecord {
            id,
            session_id: session_id.into(),
            model: model.map(str::to_owned),
            usage,
            created_at,
        })
    }

    pub fn reserve_budget_cost(
        &mut self,
        session_id: &str,
        catalog: &Catalog,
        limit: CostLimit,
        estimate: f64,
    ) -> Result<CostReservation> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let owner = transaction
            .query_row(
                "SELECT COALESCE(parent_session_id, id) FROM sessions WHERE id = ?1",
                [session_id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .ok_or_else(|| SessionError::SessionNotFound(session_id.to_owned()))?;
        let reserved: f64 = transaction.query_row(
            "SELECT COALESCE(SUM(estimated_usd), 0.0) FROM budget_reservations WHERE owner_session_id = ?1",
            [&owner],
            |row| row.get(0),
        )?;
        let reported = {
            let mut statement = transaction.prepare(
                "SELECT id, session_id, model, input_tokens, output_tokens,
                        cache_read_tokens, cache_write_tokens, created_at
                 FROM usage WHERE session_id IN (
                     SELECT id FROM sessions WHERE parent_session_id = ?1 UNION ALL SELECT ?1
                 )",
            )?;
            let rows = statement.query_map([&owner], usage_from_row)?;
            let mut reported = 0.0;
            for row in rows {
                reported += usage_cost(&row?, catalog).ok_or_else(|| SessionError::Budget(
                    "session budget cannot be checked because recorded usage has no model price".into(),
                ))?;
            }
            reported
        };
        let spent = reserved + reported;
        if !limit.allows(spent, estimate) {
            return Err(SessionError::Budget(format!(
                "session cost limit would be exceeded (USD {spent:.6} spent or reserved + {estimate:.6} estimated; limit {:.6})",
                limit.usd(),
            )));
        }
        transaction.execute(
            "INSERT INTO budget_reservations (owner_session_id, estimated_usd) VALUES (?1, ?2)",
            params![owner, estimate],
        )?;
        let id = transaction.last_insert_rowid();
        transaction.commit()?;
        Ok(CostReservation {
            id,
            estimated_usd: estimate,
        })
    }

    pub fn usage_records(&self, session_id: &str) -> Result<Vec<UsageRecord>> {
        let mut statement = self.connection.prepare(
            "SELECT id, session_id, model, input_tokens, output_tokens,
                    cache_read_tokens, cache_write_tokens, created_at
             FROM usage WHERE session_id = ?1 ORDER BY id ASC",
        )?;
        let records = statement
            .query_map([session_id], usage_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(records)
    }

    pub fn session_cost(&self, session_id: &str, catalog: &Catalog) -> Result<SessionCost> {
        if self.get_session(session_id)?.is_none() {
            return Err(SessionError::SessionNotFound(session_id.into()));
        }
        let records = self.usage_records(session_id)?;
        Ok(summarize_records(&records, catalog))
    }

    pub fn workspace_cost(&self, cwd: &str, catalog: &Catalog) -> Result<SessionCost> {
        let sessions = self.list_workspace_sessions(cwd)?;
        let mut all_records = Vec::new();
        for session in sessions {
            all_records.extend(self.usage_records(&session.id)?);
        }
        Ok(summarize_records(&all_records, catalog))
    }
}

fn summarize_records(records: &[UsageRecord], catalog: &Catalog) -> SessionCost {
    let mut usage = TokenUsage::default();
    let mut estimated_usd = Some(0.0);
    let mut models: BTreeMap<String, (TokenUsage, usize, Option<f64>)> = BTreeMap::new();

    for record in records {
        usage.merge(&record.usage);
        let record_cost = usage_cost(record, catalog);
        estimated_usd = add_cost(estimated_usd, record_cost);

        let key = record
            .model
            .clone()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "unknown".into());
        let entry = models
            .entry(key)
            .or_insert_with(|| (TokenUsage::default(), 0, Some(0.0)));
        entry.0.merge(&record.usage);
        entry.1 += 1;
        entry.2 = add_cost(entry.2, record_cost);
    }

    let by_model = models
        .into_iter()
        .map(|(model, (usage, records, estimated_usd))| ModelCost {
            model,
            usage,
            records,
            estimated_usd,
        })
        .collect();

    SessionCost {
        usage,
        records: records.len(),
        estimated_usd,
        by_model,
    }
}

fn add_cost(total: Option<f64>, part: Option<f64>) -> Option<f64> {
    match (total, part) {
        (Some(total), Some(part)) if (total + part).is_finite() => Some(total + part),
        _ => None,
    }
}

fn usage_cost(record: &UsageRecord, catalog: &Catalog) -> Option<f64> {
    let model = catalog.get(record.model.as_deref()?)?;
    model.cost_usd(&record.usage)
}

fn usage_from_row(row: &Row<'_>) -> rusqlite::Result<UsageRecord> {
    Ok(UsageRecord {
        id: row.get(0)?,
        session_id: row.get(1)?,
        model: row.get(2)?,
        usage: TokenUsage {
            input_tokens: row.get(3)?,
            output_tokens: row.get(4)?,
            cache_read_tokens: row.get(5)?,
            cache_write_tokens: row.get(6)?,
        },
        created_at: row.get(7)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::NewSession;
    use nonius_models::ModelInfo;

    fn setup_store() -> SessionStore {
        let mut store = SessionStore::in_memory().unwrap();
        store
            .create_session(NewSession {
                id: "s1".into(),
                cwd: "/workspace".into(),
                model: Some("model-a".into()),
                title: None,
            })
            .unwrap();
        store
    }

    fn catalog() -> Catalog {
        let mut catalog = Catalog::new();
        catalog.register(ModelInfo {
            id: "model-a".into(),
            provider: "test".into(),
            context_window: 10_000,
            max_output: 1_000,
            input_usd_per_mtok: Some(2.0),
            output_usd_per_mtok: Some(10.0),
            cache_read_usd_per_mtok: None,
            cache_write_usd_per_mtok: None,
            supports_images: false,
            supports_pdf: false,
            supports_tools: true,
        });
        catalog
    }

    #[test]
    fn records_usage_and_calculates_cost_from_model_catalog() {
        let mut store = setup_store();
        store
            .record_usage(
                "s1",
                Some("model-a"),
                TokenUsage {
                    input_tokens: 1_000,
                    output_tokens: 1_000,
                    cache_read_tokens: 500,
                    cache_write_tokens: 0,
                },
            )
            .unwrap();
        store
            .record_usage(
                "s1",
                Some("model-a"),
                TokenUsage {
                    input_tokens: 2_000,
                    ..TokenUsage::default()
                },
            )
            .unwrap();

        let cost = store.session_cost("s1", &catalog()).unwrap();
        assert_eq!(
            cost.usage,
            TokenUsage {
                input_tokens: 3_000,
                output_tokens: 1_000,
                cache_read_tokens: 500,
                cache_write_tokens: 0,
            }
        );
        assert_eq!(cost.records, 2);
        assert!((cost.estimated_usd.unwrap() - 0.017).abs() < 1e-12);
    }

    #[test]
    fn unknown_model_price_does_not_report_a_partial_total() {
        let mut store = setup_store();
        store
            .record_usage(
                "s1",
                Some("missing-model"),
                TokenUsage {
                    input_tokens: 100,
                    ..TokenUsage::default()
                },
            )
            .unwrap();

        assert_eq!(
            store.session_cost("s1", &catalog()).unwrap().estimated_usd,
            None
        );
        assert!(matches!(
            store.session_cost("missing", &catalog()),
            Err(SessionError::SessionNotFound(_))
        ));
    }

    #[test]
    fn budget_reservations_include_children_and_reconcile_with_reported_costs() {
        let mut store = setup_store();
        store
            .create_subagent_session(
                NewSession {
                    id: "child".into(),
                    cwd: "/workspace".into(),
                    model: Some("model-a".into()),
                    title: None,
                },
                "s1",
            )
            .unwrap();
        let limit = CostLimit::new(1.0).unwrap();
        let catalog = catalog();
        let charge = store
            .reserve_budget_cost("child", &catalog, limit, 0.75)
            .unwrap();
        assert!(matches!(
            store.reserve_budget_cost("s1", &catalog, limit, 0.5),
            Err(SessionError::Budget(_))
        ));
        store
            .record_usage_with_reservation(
                "child",
                Some("model-a"),
                TokenUsage {
                    input_tokens: 100_000,
                    ..TokenUsage::default()
                },
                Some((charge, 0.0)),
            )
            .unwrap();
        assert!(matches!(
            store.reserve_budget_cost("s1", &catalog, limit, 0.85),
            Err(SessionError::Budget(_))
        ));
        assert!(store
            .reserve_budget_cost("s1", &catalog, limit, 0.75)
            .is_ok());
    }

    #[test]
    fn workspace_cost_aggregates_sessions_in_cwd_only() {
        let mut store = SessionStore::in_memory().unwrap();
        let catalog = Catalog::default();
        store
            .create_session(NewSession {
                id: "w1".into(),
                cwd: "/ws-a".into(),
                model: None,
                title: None,
            })
            .unwrap();
        store
            .create_session(NewSession {
                id: "w2".into(),
                cwd: "/ws-a".into(),
                model: None,
                title: None,
            })
            .unwrap();
        store
            .create_session(NewSession {
                id: "other".into(),
                cwd: "/ws-b".into(),
                model: None,
                title: None,
            })
            .unwrap();
        store
            .record_usage(
                "w1",
                None,
                TokenUsage {
                    input_tokens: 100,
                    output_tokens: 50,
                    ..TokenUsage::default()
                },
            )
            .unwrap();
        store
            .record_usage(
                "w2",
                None,
                TokenUsage {
                    input_tokens: 200,
                    output_tokens: 25,
                    ..TokenUsage::default()
                },
            )
            .unwrap();
        store
            .record_usage(
                "other",
                None,
                TokenUsage {
                    input_tokens: 999,
                    ..TokenUsage::default()
                },
            )
            .unwrap();
        let total = store.workspace_cost("/ws-a", &catalog).unwrap();
        assert_eq!(total.records, 2);
        assert_eq!(total.usage.input_tokens, 300);
        assert_eq!(total.usage.output_tokens, 75);
        assert_eq!(total.by_model.len(), 1);
        assert_eq!(total.by_model[0].model, "unknown");
        assert!(total.format_report("Workspace usage").contains("unknown"));
    }
}
