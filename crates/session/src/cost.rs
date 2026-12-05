//! Pencatatan pemakaian dan estimasi biaya berdasarkan harga katalog model.

use crate::store::{timestamp_now, Result, SessionError, SessionStore, UsageRecord};
use loom_models::Catalog;
use loom_protocol::TokenUsage;
use rusqlite::{params, Row};

#[derive(Clone, Debug, PartialEq)]
pub struct SessionCost {
    pub usage: TokenUsage,
    pub records: usize,
    /// `None` bila harga salah satu model tidak diketahui.
    pub estimated_usd: Option<f64>,
}

impl SessionStore {
    pub fn record_usage(
        &mut self,
        session_id: &str,
        model: Option<&str>,
        usage: TokenUsage,
    ) -> Result<UsageRecord> {
        if model.is_some_and(|model| model.trim().is_empty()) {
            return Err(SessionError::InvalidInput(
                "id model pemakaian tidak boleh kosong".into(),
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
        let mut usage = TokenUsage::default();
        let mut estimated_usd = Some(0.0);
        for record in &records {
            usage.merge(&record.usage);
            let record_cost = record
                .model
                .as_deref()
                .and_then(|model| catalog.get(model))
                .and_then(|model| model.cost_usd(&record.usage));
            estimated_usd = match (estimated_usd, record_cost) {
                (Some(total), Some(cost)) if (total + cost).is_finite() => Some(total + cost),
                _ => None,
            };
        }

        Ok(SessionCost {
            usage,
            records: records.len(),
            estimated_usd,
        })
    }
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
    use loom_models::ModelInfo;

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
}
