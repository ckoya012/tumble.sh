//! Content-free, provider-reported model-call accounting. Not a billing invoice.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{FromRow, PgPool};
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tokens {
    pub input: i64,
    pub output: i64,
    pub cached: Option<i64>,
    pub reasoning: Option<i64>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Observation {
    #[default]
    Missing,
    Invalid,
    Reported(Tokens),
}
impl Observation {
    pub fn parse(value: &Value) -> Self {
        if value.is_null() {
            return Self::Missing;
        }
        let parse = || {
            let count = |a: &str, b: &str| {
                value
                    .get(a)
                    .or_else(|| value.get(b))?
                    .as_i64()
                    .filter(|n| (0..=1_000_000_000).contains(n))
            };
            let input = count("prompt_tokens", "input_tokens")?;
            let output = count("completion_tokens", "output_tokens")?;
            let total = input.checked_add(output)?;
            if let Some(n) = value.get("total_tokens")
                && n.as_i64() != Some(total)
            {
                return None;
            }
            let detail = |a: &str, b: &str, key: &str, max: i64| -> Option<Option<i64>> {
                let raw = value
                    .get(a)
                    .or_else(|| value.get(b))
                    .and_then(|v| v.get(key));
                match raw {
                    None => Some(None),
                    Some(n) => n.as_i64().filter(|n| *n >= 0 && *n <= max).map(Some),
                }
            };
            Some(Tokens {
                input,
                output,
                cached: detail(
                    "prompt_tokens_details",
                    "input_tokens_details",
                    "cached_tokens",
                    input,
                )?,
                reasoning: detail(
                    "completion_tokens_details",
                    "output_tokens_details",
                    "reasoning_tokens",
                    output,
                )?,
            })
        };
        parse().map(Self::Reported).unwrap_or(Self::Invalid)
    }
}

/// Rates are integer micro-USD per MILLION tokens; no floating-point billing math.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Price {
    pub provider: String,
    pub model: String,
    pub input_microusd_per_million: i64,
    pub output_microusd_per_million: i64,
    pub cached_input_microusd_per_million: Option<i64>,
}
#[derive(Clone, Default)]
pub struct Pricing(Arc<Vec<Price>>);
impl Pricing {
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        let prices: Vec<Price> =
            serde_json::from_str(text).map_err(|_| "Invalid MODEL_PRICING_JSON")?;
        if prices.len() > 100 {
            return Err("Too many pricing entries");
        }
        let mut seen = std::collections::HashSet::new();
        for p in &prices {
            let url = reqwest::Url::parse(&p.provider).map_err(|_| "Invalid pricing origin")?;
            if url.origin().ascii_serialization() != p.provider
                || !url.username().is_empty()
                || url.password().is_some()
                || !matches!(url.scheme(), "http" | "https")
                || p.model.is_empty()
                || p.model.len() > 256
                || p.input_microusd_per_million < 0
                || p.output_microusd_per_million < 0
                || p.cached_input_microusd_per_million.is_some_and(|r| r < 0)
                || !seen.insert((p.provider.clone(), p.model.clone()))
            {
                return Err("Invalid or duplicate pricing rule");
            }
        }
        Ok(Self(Arc::new(prices)))
    }
    pub fn from_env() -> Self {
        match std::env::var("MODEL_PRICING_JSON") {
            Ok(s) if !s.trim().is_empty() => Self::parse(&s).unwrap_or_else(|_| {
                tracing::warn!("Invalid MODEL_PRICING_JSON; costs remain unknown");
                Self::default()
            }),
            _ => Self::default(),
        }
    }
    fn price(&self, provider: &str, requested: &str, reported: Option<&str>) -> Option<Price> {
        // Aliases/routing must not accidentally apply a requested model's rate to another model.
        let model = reported.unwrap_or(requested);
        self.0
            .iter()
            .find(|p| p.provider == provider && p.model == model)
            .cloned()
    }
}
fn cost(t: &Tokens, p: &Price) -> Option<i64> {
    let cached = i128::from(t.cached.unwrap_or(0));
    let value = (i128::from(t.input) - cached)
        .checked_mul(p.input_microusd_per_million.into())?
        .checked_add(
            cached.checked_mul(
                p.cached_input_microusd_per_million
                    .unwrap_or(p.input_microusd_per_million)
                    .into(),
            )?,
        )?
        .checked_add(i128::from(t.output).checked_mul(p.output_microusd_per_million.into())?)?;
    i64::try_from(value.checked_add(999_999)? / 1_000_000).ok()
}

/// Accounting rows could not be written in time; the call must not proceed unrecorded.
#[derive(Debug)]
pub struct AccountingUnavailable;

#[derive(Clone)]
pub struct Context {
    pool: PgPool,
    pub operation: Uuid,
    exploration: Uuid,
    node: Uuid,
    turn: Option<Uuid>,
    pricing: Pricing,
}
impl Context {
    pub fn new(pool: PgPool, exploration: Uuid, node: Uuid, pricing: Pricing) -> Self {
        Self {
            pool,
            operation: Uuid::new_v4(),
            exploration,
            node,
            turn: None,
            pricing,
        }
    }
    pub async fn link_turn(&mut self, turn: Uuid) -> Result<(), AccountingUnavailable> {
        bounded(async {
            let mut connection =
                tumble_telemetry::quiz_stage("quiz_db_pool_wait", self.pool.acquire()).await?;
            let _execute = tumble_telemetry::QuizStage::new("quiz_db_execute");
            sqlx::query(
                "UPDATE model_usage SET turn_id=$1 WHERE operation_id=$2 AND exploration_id=$3",
            )
            .bind(turn)
            .bind(self.operation)
            .bind(self.exploration)
            .execute(&mut *connection)
            .await
        })
        .await?;
        self.turn = Some(turn);
        Ok(())
    }
    pub async fn begin(
        &self,
        stage: &'static str,
        provider: &str,
        model: &str,
    ) -> Result<Call, AccountingUnavailable> {
        if model.len() > 256 || provider.len() > 2048 {
            return Err(AccountingUnavailable);
        }
        let id = Uuid::new_v4();
        bounded(async {
            let mut connection=tumble_telemetry::quiz_stage("quiz_db_pool_wait", self.pool.acquire()).await?;
            let _execute=tumble_telemetry::QuizStage::new("quiz_db_execute");
            sqlx::query("INSERT INTO model_usage(id,operation_id,exploration_id,node_id,turn_id,stage,provider,model) VALUES($1,$2,$3,$4,$5,$6,$7,$8)")
            .bind(id).bind(self.operation).bind(self.exploration).bind(self.node).bind(self.turn)
            .bind(stage).bind(provider).bind(model).execute(&mut *connection).await
        }).await?;
        Ok(Call {
            context: self.clone(),
            id,
            provider: provider.to_owned(),
            model: model.to_owned(),
            reported_model: None,
            observation: Observation::Missing,
            closed: false,
        })
    }
}
async fn bounded<F, T>(future: F) -> Result<T, AccountingUnavailable>
where
    F: std::future::Future<Output = Result<T, sqlx::Error>>,
{
    match tokio::time::timeout(Duration::from_secs(3), future).await {
        Ok(Ok(result)) => Ok(result),
        _ => {
            tracing::warn!("Model usage persistence unavailable; accounting may be incomplete");
            Err(AccountingUnavailable)
        }
    }
}

pub struct Call {
    context: Context,
    id: Uuid,
    provider: String,
    model: String,
    reported_model: Option<String>,
    observation: Observation,
    closed: bool,
}
impl Call {
    pub fn observe(&mut self, usage: Observation, model: Option<&str>) {
        if let Some(m) = model.filter(|m| !m.is_empty() && m.len() <= 256) {
            self.reported_model = Some(m.to_owned());
        }
        // Usage snapshots are cumulative, not additive. Ignore absent snapshots.
        if !matches!(usage, Observation::Missing) {
            self.observation = usage;
        }
    }
    async fn save(&self, status: &'static str) -> Result<(), AccountingUnavailable> {
        let tokens = match &self.observation {
            Observation::Reported(t) => Some(t),
            _ => None,
        };
        let price =
            self.context
                .pricing
                .price(&self.provider, &self.model, self.reported_model.as_deref());
        let estimate = tokens.and_then(|t| price.as_ref().and_then(|p| cost(t, p)));
        let usage_status = match self.observation {
            Observation::Missing => "missing",
            Observation::Invalid => "invalid",
            Observation::Reported(_) => "reported",
        };
        bounded(sqlx::query("UPDATE model_usage SET status=$2,usage_status=$3,input_tokens=$4,output_tokens=$5,cached_input_tokens=$6,reasoning_tokens=$7,reported_model=$8,input_rate_microusd=$9,output_rate_microusd=$10,cached_input_rate_microusd=$11,estimated_cost_microusd=$12,finished_at=now() WHERE id=$1 AND status='pending'")
            .bind(self.id).bind(status).bind(usage_status).bind(tokens.map(|t|t.input)).bind(tokens.map(|t|t.output))
            .bind(tokens.and_then(|t|t.cached)).bind(tokens.and_then(|t|t.reasoning)).bind(&self.reported_model)
            .bind(price.as_ref().map(|p|p.input_microusd_per_million)).bind(price.as_ref().map(|p|p.output_microusd_per_million))
            .bind(price.as_ref().and_then(|p|p.cached_input_microusd_per_million)).bind(estimate).execute(&self.context.pool)).await?;
        Ok(())
    }
    pub fn finish_later(self, succeeded: bool) {
        tokio::spawn(async move {
            self.finish(succeeded).await;
        });
    }
    pub async fn finish(mut self, succeeded: bool) {
        let _ = self
            .save(if succeeded { "succeeded" } else { "failed" })
            .await;
        self.closed = true;
    }
}
impl Drop for Call {
    fn drop(&mut self) {
        if self.closed {
            return;
        }
        let call = Self {
            context: self.context.clone(),
            id: self.id,
            provider: self.provider.clone(),
            model: self.model.clone(),
            reported_model: self.reported_model.clone(),
            observation: self.observation.clone(),
            closed: true,
        };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = call.save("interrupted").await;
            });
        }
    }
}

#[derive(Serialize, FromRow)]
pub struct Totals {
    pub calls: i64,
    pub pending_calls: i64,
    pub failed_calls: i64,
    pub interrupted_calls: i64,
    pub unknown_outcome_calls: i64,
    pub reported_usage_calls: i64,
    pub missing_usage_calls: i64,
    pub invalid_usage_calls: i64,
    pub known_input_tokens: i64,
    pub known_output_tokens: i64,
    pub known_cached_input_tokens: i64,
    pub known_reasoning_tokens: i64,
    pub priced_calls: i64,
    pub unpriced_calls: i64,
    pub known_estimated_cost_microusd: i64,
}
#[derive(Serialize, FromRow)]
pub struct Group {
    pub stage: String,
    pub provider: String,
    pub model: String,
    pub calls: i64,
    pub known_input_tokens: i64,
    pub known_output_tokens: i64,
    pub priced_calls: i64,
    pub known_estimated_cost_microusd: i64,
}
#[derive(Serialize)]
pub struct Report {
    pub coverage: &'static str,
    pub currency: &'static str,
    pub cost_is_estimate: bool,
    pub accounting_incomplete: bool,
    pub costs_incomplete: bool,
    pub since: DateTime<Utc>,
    pub totals: Totals,
    pub by_stage_model: Vec<Group>,
    pub groups_truncated: bool,
}
pub async fn report(
    pool: &PgPool,
    exploration: Option<Uuid>,
    turn: Option<Uuid>,
    since: DateTime<Utc>,
) -> Result<Report, sqlx::Error> {
    let filter = " WHERE ($1::uuid IS NULL OR exploration_id=$1) AND ($2::uuid IS NULL OR turn_id=$2) AND started_at >= $3";
    // Read both aggregates in one repeatable-read snapshot while background calls finalize.
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    let totals:Totals=sqlx::query_as(&format!("SELECT count(*) AS calls,count(*) FILTER(WHERE status='pending') AS pending_calls,count(*) FILTER(WHERE status='failed') AS failed_calls,count(*) FILTER(WHERE status='interrupted') AS interrupted_calls,count(*) FILTER(WHERE status='unknown') AS unknown_outcome_calls,count(*) FILTER(WHERE usage_status='reported') AS reported_usage_calls,count(*) FILTER(WHERE usage_status='missing') AS missing_usage_calls,count(*) FILTER(WHERE usage_status='invalid') AS invalid_usage_calls,coalesce(sum(input_tokens),0)::bigint AS known_input_tokens,coalesce(sum(output_tokens),0)::bigint AS known_output_tokens,coalesce(sum(cached_input_tokens),0)::bigint AS known_cached_input_tokens,coalesce(sum(reasoning_tokens),0)::bigint AS known_reasoning_tokens,count(estimated_cost_microusd) AS priced_calls,count(*)-count(estimated_cost_microusd) AS unpriced_calls,coalesce(sum(estimated_cost_microusd),0)::bigint AS known_estimated_cost_microusd FROM model_usage{filter}"))
        .bind(exploration).bind(turn).bind(since).fetch_one(&mut *tx).await?;
    let mut groups:Vec<Group>=sqlx::query_as(&format!("SELECT stage,provider,coalesce(reported_model,model) AS model,count(*) AS calls,coalesce(sum(input_tokens),0)::bigint AS known_input_tokens,coalesce(sum(output_tokens),0)::bigint AS known_output_tokens,count(estimated_cost_microusd) AS priced_calls,coalesce(sum(estimated_cost_microusd),0)::bigint AS known_estimated_cost_microusd FROM model_usage{filter} GROUP BY stage,provider,coalesce(reported_model,model) ORDER BY stage,provider,coalesce(reported_model,model) LIMIT 201"))
        .bind(exploration).bind(turn).bind(since).fetch_all(&mut *tx).await?;
    tx.commit().await?;
    let groups_truncated = groups.len() > 200;
    groups.truncate(200);
    Ok(Report {
        coverage: "Instrumented API chat attempts only; excludes historical backfill, query embeddings and ingestion",
        currency: "USD",
        cost_is_estimate: true,
        accounting_incomplete: totals.reported_usage_calls != totals.calls
            || totals.pending_calls > 0
            || totals.unknown_outcome_calls > 0
            || totals.interrupted_calls > 0,
        costs_incomplete: totals.unpriced_calls > 0
            || totals.pending_calls > 0
            || totals.interrupted_calls > 0
            || totals.unknown_outcome_calls > 0,
        since,
        totals,
        by_stage_model: groups,
        groups_truncated,
    })
}

#[cfg(test)]
#[path = "tests/usage.rs"]
mod tests;
