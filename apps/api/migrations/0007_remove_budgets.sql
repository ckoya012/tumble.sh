-- Spending limits belong to the model provider, so new targets have no budget.
-- Historical budget, paid-request and generation_usage rows stay for audit; nothing reads them.
ALTER TABLE kb_ingestion_targets ALTER COLUMN budget_id DROP NOT NULL;
