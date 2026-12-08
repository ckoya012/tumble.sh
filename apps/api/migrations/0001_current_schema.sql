CREATE FUNCTION valid_knowledge_selection(value text) RETURNS boolean
LANGUAGE plpgsql IMMUTABLE STRICT AS $$
DECLARE selection jsonb;
BEGIN
    IF value IN ('general', 'hacker_news') THEN RETURN true; END IF;
    selection := value::jsonb;
    IF jsonb_typeof(selection) <> 'array' THEN RETURN false; END IF;
    IF jsonb_array_length(selection) > 32 THEN RETURN false; END IF;
    RETURN NOT EXISTS (
        SELECT 1 FROM jsonb_array_elements(selection) item
        WHERE jsonb_typeof(item) <> 'string'
           OR (item #>> '{}') !~ '^[a-z0-9_]{1,64}$'
           OR (item #>> '{}') = 'general'
    ) AND (SELECT count(*) = count(DISTINCT item) FROM jsonb_array_elements(selection) item);
EXCEPTION WHEN invalid_text_representation THEN RETURN false;
END;
$$;

CREATE TABLE explorations (
    id uuid PRIMARY KEY,
    title text NOT NULL CHECK (length(title) BETWEEN 1 AND 500),
    root_node_id uuid NOT NULL,
    write_token_hash bytea NOT NULL CHECK (octet_length(write_token_hash) = 32),
    share_token_hash bytea CHECK (share_token_hash IS NULL OR octet_length(share_token_hash) = 32),
    created_at timestamptz NOT NULL DEFAULT now(),
    knowledge_base text NOT NULL DEFAULT 'general',
    last_activity_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT explorations_knowledge_base_check CHECK (valid_knowledge_selection(knowledge_base))
);

CREATE TABLE nodes (
    id uuid PRIMARY KEY,
    exploration_id uuid NOT NULL REFERENCES explorations(id) ON DELETE CASCADE,
    parent_id uuid REFERENCES nodes(id) ON DELETE CASCADE,
    title text NOT NULL CHECK (length(title) BETWEEN 1 AND 500),
    depth integer NOT NULL CHECK (depth >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    origin_turn_id uuid,
    origin_response text,
    knowledge_base text,
    CONSTRAINT nodes_knowledge_base_check CHECK (valid_knowledge_selection(knowledge_base))
);

CREATE TABLE turns (
    id uuid PRIMARY KEY,
    node_id uuid NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    prompt text NOT NULL CHECK (length(prompt) > 0),
    response text NOT NULL DEFAULT '',
    status text NOT NULL CHECK (status IN ('running', 'completed', 'failed')),
    error text,
    created_at timestamptz NOT NULL DEFAULT now(),
    completed_at timestamptz,
    retrieval_status text NOT NULL DEFAULT 'not_requested'
    CHECK (retrieval_status IN ('not_requested', 'matched', 'no_matches')),
    sources jsonb NOT NULL DEFAULT '[]'::jsonb
    CHECK (jsonb_typeof(sources) = 'array'),
    attempted_at timestamptz NOT NULL DEFAULT now(),
    superseded_at timestamptz,
    revises_turn_id uuid REFERENCES turns(id) ON DELETE SET NULL,
    context_stale boolean NOT NULL DEFAULT false,
    request_key uuid,
    request_fingerprint text,
    lease_expires_at timestamptz NOT NULL DEFAULT (now() + interval '90 seconds'),
    concept_annotations JSONB NOT NULL DEFAULT '[]'::jsonb,
    concept_annotation_status TEXT NOT NULL DEFAULT 'not_requested'
    CHECK (concept_annotation_status IN ('not_requested','pending','ready','failed')),
    concept_annotation_requested_at TIMESTAMPTZ,
    knowledge_base text NOT NULL DEFAULT 'general',
    CONSTRAINT turns_knowledge_base_check CHECK (valid_knowledge_selection(knowledge_base))
);

CREATE TABLE exploration_shares (
    token_hash bytea PRIMARY KEY CHECK (octet_length(token_hash) = 32),
    exploration_id uuid NOT NULL REFERENCES explorations(id) ON DELETE CASCADE,
    node_id uuid REFERENCES nodes(id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE exploration_attachments (
    exploration_id uuid PRIMARY KEY REFERENCES explorations(id) ON DELETE CASCADE,
    filename text NOT NULL,
    content text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE request_buckets (
    key text NOT NULL,
    window_start timestamptz NOT NULL,
    count bigint NOT NULL CHECK (count > 0),
    PRIMARY KEY (key, window_start)
);

CREATE TABLE generation_usage (
    attempt_id uuid PRIMARY KEY,
    exploration_id uuid NOT NULL,
    attempted_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE model_usage (
    id uuid PRIMARY KEY,
    operation_id uuid NOT NULL,
    exploration_id uuid REFERENCES explorations(id) ON DELETE SET NULL,
    node_id uuid REFERENCES nodes(id) ON DELETE SET NULL,
    turn_id uuid REFERENCES turns(id) ON DELETE SET NULL,
    stage text NOT NULL,
    provider text NOT NULL,
    model text NOT NULL,
    reported_model text,
    status text NOT NULL DEFAULT 'pending' CHECK(status IN ('pending','succeeded','failed','interrupted','unknown')),
    usage_status text NOT NULL DEFAULT 'missing' CHECK(usage_status IN ('missing','reported','invalid')),
    input_tokens bigint CHECK(input_tokens >= 0),
    output_tokens bigint CHECK(output_tokens >= 0),
    cached_input_tokens bigint CHECK(cached_input_tokens >= 0 AND cached_input_tokens <= input_tokens),
    reasoning_tokens bigint CHECK(reasoning_tokens >= 0 AND reasoning_tokens <= output_tokens),
    input_rate_microusd bigint CHECK(input_rate_microusd >= 0),
    output_rate_microusd bigint CHECK(output_rate_microusd >= 0),
    cached_input_rate_microusd bigint CHECK(cached_input_rate_microusd >= 0),
    estimated_cost_microusd bigint CHECK(estimated_cost_microusd >= 0),
    started_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL DEFAULT now()+interval '5 minutes',
    finished_at timestamptz,
    CHECK ((usage_status='reported') = (input_tokens IS NOT NULL AND output_tokens IS NOT NULL)),
    CONSTRAINT model_usage_stage_check CHECK(stage IN ('answer','rewrite','concepts','rerank','quiz','summary','sketch_recognition','sketch_assessment'))
);

CREATE TABLE learning_quizzes (
    id uuid PRIMARY KEY,
    exploration_id uuid NOT NULL REFERENCES explorations(id) ON DELETE CASCADE,
    turn_id uuid NOT NULL REFERENCES turns(id) ON DELETE CASCADE,
    content jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    requested_count integer NOT NULL DEFAULT 3
    CHECK(requested_count IN (3,5,10)),
    CONSTRAINT learning_quizzes_question_count_check
    CHECK(jsonb_array_length(content->'questions') BETWEEN 1 AND requested_count),
    generation_policy text NOT NULL DEFAULT 'legacy'
    CHECK(generation_policy IN ('legacy','adaptive_v1')),
    CONSTRAINT learning_quizzes_turn_policy_key
    UNIQUE(turn_id,requested_count,generation_policy),
    CONSTRAINT learning_quizzes_adaptive_count_check
    CHECK(generation_policy='legacy' OR (requested_count=5 AND jsonb_array_length(content->'questions') BETWEEN 3 AND 5))
);

CREATE TABLE quiz_attempts (
    id uuid PRIMARY KEY,
    quiz_id uuid NOT NULL REFERENCES learning_quizzes(id) ON DELETE CASCADE,
    choices jsonb NOT NULL,
    score integer NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT quiz_attempts_score_check CHECK(score BETWEEN 0 AND 10)
);

CREATE TABLE learning_summaries (
    id uuid PRIMARY KEY,
    exploration_id uuid NOT NULL REFERENCES explorations(id) ON DELETE CASCADE,
    snapshot_hash text NOT NULL,
    content jsonb NOT NULL,
    sources jsonb NOT NULL,
    total_answers bigint NOT NULL,
    shortened boolean NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE(exploration_id, snapshot_hash)
);

CREATE TABLE sketchboards (
    exploration_id uuid PRIMARY KEY REFERENCES explorations(id) ON DELETE CASCADE,
    revision bigint NOT NULL CHECK(revision > 0),
    document jsonb NOT NULL,
    recognition jsonb,
    recognition_drawing_hash text,
    assessment jsonb,
    assessment_document_hash text,
    assessment_snapshot_hash text,
    assessment_sources jsonb,
    assessment_total_answers bigint,
    assessment_shortened boolean,
    updated_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT sketchboards_assessment_shape CHECK (
    assessment IS NULL OR (
        jsonb_typeof(assessment)='object'
        AND assessment ? 'correct' AND assessment ? 'improvements'
        AND (assessment - 'correct' - 'improvements')='{}'::jsonb
        AND jsonb_typeof(assessment->'correct')='array'
        AND jsonb_typeof(assessment->'improvements')='array'
    )
)
);

CREATE TABLE exploration_roadmaps (
    exploration_id uuid PRIMARY KEY REFERENCES explorations(id) ON DELETE CASCADE,
    roadmap_id text NOT NULL,
    curriculum_version integer NOT NULL CHECK (curriculum_version > 0),
    topic_id text NOT NULL,
    snapshot jsonb NOT NULL CHECK (jsonb_typeof(snapshot) = 'object'),
    created_at timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE explorations
    ADD CONSTRAINT explorations_root_node_fk
    FOREIGN KEY (root_node_id) REFERENCES nodes(id) ON DELETE CASCADE
    DEFERRABLE INITIALLY DEFERRED;

ALTER TABLE nodes ADD CONSTRAINT nodes_origin_turn_id_fkey
    FOREIGN KEY (origin_turn_id) REFERENCES turns(id) ON DELETE SET NULL;

CREATE INDEX nodes_exploration_idx ON nodes(exploration_id, created_at);
CREATE INDEX nodes_parent_idx ON nodes(parent_id);
CREATE INDEX turns_node_idx ON turns(node_id, created_at);
CREATE UNIQUE INDEX turns_one_running_per_node ON turns(node_id) WHERE status = 'running';
CREATE INDEX exploration_shares_exploration_idx ON exploration_shares(exploration_id);
CREATE INDEX exploration_shares_node_idx ON exploration_shares(node_id);
CREATE INDEX nodes_origin_turn_idx ON nodes(origin_turn_id);
CREATE INDEX turns_attempted_at ON turns(attempted_at);
CREATE UNIQUE INDEX turns_request_key ON turns(node_id, request_key) WHERE request_key IS NOT NULL;
CREATE INDEX turns_visible_history ON turns(node_id, created_at, id) WHERE superseded_at IS NULL;
CREATE INDEX turns_expired_leases ON turns(lease_expires_at) WHERE status = 'running';
CREATE INDEX explorations_activity ON explorations(last_activity_at);
CREATE INDEX generation_usage_time ON generation_usage(attempted_at);
CREATE INDEX generation_usage_exploration_time ON generation_usage(exploration_id, attempted_at);
CREATE INDEX turns_pending_concepts ON turns(concept_annotation_requested_at)
    WHERE concept_annotation_status='pending';
CREATE INDEX model_usage_exploration_time ON model_usage(exploration_id,started_at);
CREATE INDEX model_usage_time ON model_usage(started_at);
CREATE INDEX model_usage_operation ON model_usage(operation_id);
CREATE INDEX model_usage_pending ON model_usage(expires_at) WHERE status='pending';
CREATE INDEX model_usage_node ON model_usage(node_id) WHERE node_id IS NOT NULL;
CREATE INDEX model_usage_turn ON model_usage(turn_id) WHERE turn_id IS NOT NULL;
CREATE INDEX nodes_learning_search_idx ON nodes USING gin (to_tsvector('simple'::regconfig, title));
CREATE INDEX turns_learning_search_idx ON turns USING gin (
    to_tsvector('simple'::regconfig, prompt || ' ' || response)
) WHERE superseded_at IS NULL AND status != 'running';
CREATE INDEX learning_quizzes_exploration ON learning_quizzes(exploration_id);
CREATE INDEX quiz_attempts_quiz ON quiz_attempts(quiz_id);
CREATE INDEX learning_summaries_latest ON learning_summaries(exploration_id,created_at DESC);
