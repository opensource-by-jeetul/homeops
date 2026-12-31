-- HomeOps initial schema: inventory, evidence, history, auth, audit.

CREATE TABLE provider (
    id                uuid PRIMARY KEY,
    kind              text NOT NULL,                 -- 'kubernetes'
    name              text NOT NULL UNIQUE,
    connected         boolean NOT NULL DEFAULT false,
    last_error        text,
    last_connected_at timestamptz,
    kind_status       jsonb NOT NULL DEFAULT '{}',   -- kind -> {state, ..., at}
    created_at        timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE entity (
    id            uuid PRIMARY KEY,
    provider_id   uuid NOT NULL REFERENCES provider(id) ON DELETE CASCADE,
    kind          text NOT NULL,
    natural_key   text NOT NULL,                     -- stable logical identity
    name          text NOT NULL,
    namespace     text,
    incarnation   text,                              -- e.g. Kubernetes UID
    labels        jsonb NOT NULL DEFAULT '{}',
    attributes    jsonb NOT NULL DEFAULT '{}',
    tracked       jsonb NOT NULL DEFAULT '{}',
    health        text NOT NULL CHECK (health IN ('ok', 'warning', 'critical', 'unknown')),
    first_seen_at timestamptz NOT NULL,
    last_seen_at  timestamptz NOT NULL,
    deleted_at    timestamptz,
    UNIQUE (provider_id, natural_key)
);
CREATE INDEX entity_kind_idx ON entity (provider_id, kind) WHERE deleted_at IS NULL;
CREATE INDEX entity_namespace_idx ON entity (namespace) WHERE deleted_at IS NULL;
CREATE INDEX entity_labels_idx ON entity USING gin (labels jsonb_path_ops);

-- Evidence is owned by the entity whose state produced it and replaced on every upsert.
CREATE TABLE evidence (
    id               bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    provider_id      uuid NOT NULL REFERENCES provider(id) ON DELETE CASCADE,
    source_entity_id uuid NOT NULL REFERENCES entity(id) ON DELETE CASCADE,
    from_key         text NOT NULL,
    to_key           text NOT NULL,
    rel_type         text NOT NULL,
    basis            text NOT NULL CHECK (basis IN ('declared', 'observed', 'inferred')),
    rule_id          text NOT NULL,
    detail           jsonb NOT NULL DEFAULT '{}',
    observed_at      timestamptz NOT NULL
);
CREATE INDEX evidence_from_idx ON evidence (provider_id, from_key);
CREATE INDEX evidence_to_idx ON evidence (provider_id, to_key);
CREATE INDEX evidence_source_idx ON evidence (source_entity_id);

-- Service selector evidence is derived on read, so it is always consistent with current
-- Pod labels without a recomputation job. matchLabels semantics == jsonb containment.
CREATE VIEW evidence_all AS
SELECT provider_id, source_entity_id, from_key, to_key, rel_type, basis, rule_id, detail, observed_at
FROM evidence
UNION ALL
SELECT svc.provider_id, svc.id, svc.natural_key, pod.natural_key, 'routes_to', 'declared',
       'k8s.service.selector', jsonb_build_object('selector', svc.attributes -> 'selector'),
       svc.last_seen_at
FROM entity svc
JOIN entity pod
  ON pod.provider_id = svc.provider_id
 AND pod.kind = 'Pod'
 AND pod.namespace = svc.namespace
 AND pod.deleted_at IS NULL
 AND pod.labels @> (svc.attributes -> 'selector')
WHERE svc.kind = 'Service'
  AND svc.deleted_at IS NULL
  AND jsonb_typeof(svc.attributes -> 'selector') = 'object'
  AND svc.attributes -> 'selector' <> '{}'::jsonb;

-- One row per (from, to, type) with its effective basis:
-- confirmed = observed evidence agrees with declared/inferred evidence.
CREATE VIEW relation AS
SELECT provider_id, from_key, to_key, rel_type,
       CASE
           WHEN bool_or(basis = 'observed') AND bool_or(basis IN ('declared', 'inferred')) THEN 'confirmed'
           WHEN bool_or(basis = 'declared') THEN 'declared'
           WHEN bool_or(basis = 'observed') THEN 'observed'
           ELSE 'inferred'
       END AS basis,
       jsonb_agg(jsonb_build_object('basis', basis, 'rule_id', rule_id, 'detail', detail,
                                    'observed_at', observed_at) ORDER BY basis, rule_id) AS evidence,
       max(observed_at) AS last_observed_at
FROM evidence_all
GROUP BY provider_id, from_key, to_key, rel_type;

CREATE TABLE entity_change (
    id        bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    entity_id uuid NOT NULL REFERENCES entity(id) ON DELETE CASCADE,
    at        timestamptz NOT NULL,
    change    text NOT NULL CHECK (change IN ('created', 'updated', 'recreated', 'deleted', 'restored')),
    diff      jsonb NOT NULL DEFAULT '{}'
);
CREATE INDEX entity_change_entity_idx ON entity_change (entity_id, at DESC);
CREATE INDEX entity_change_at_idx ON entity_change (at DESC);

CREATE TABLE app_user (
    id            uuid PRIMARY KEY,
    username      text NOT NULL UNIQUE,
    password_hash text NOT NULL,
    role          text NOT NULL CHECK (role IN ('viewer', 'operator', 'admin')),
    created_at    timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE user_session (
    token_hash bytea PRIMARY KEY,
    user_id    uuid NOT NULL REFERENCES app_user(id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL
);

CREATE TABLE api_token (
    id           uuid PRIMARY KEY,
    name         text NOT NULL,
    token_hash   bytea NOT NULL UNIQUE,
    scopes       text[] NOT NULL,
    created_by   uuid REFERENCES app_user(id) ON DELETE SET NULL,
    created_at   timestamptz NOT NULL DEFAULT now(),
    expires_at   timestamptz,
    last_used_at timestamptz,
    revoked_at   timestamptz
);

CREATE TABLE audit_event (
    id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    at          timestamptz NOT NULL DEFAULT now(),
    actor_type  text NOT NULL,          -- user | token | system | anonymous
    actor_id    text,
    action      text NOT NULL,          -- e.g. 'api.POST /api/v1/tokens', 'mcp.search_resources'
    target      text,
    detail      jsonb NOT NULL DEFAULT '{}',
    outcome     text NOT NULL,          -- ok | denied | error
    duration_ms integer
);
CREATE INDEX audit_event_at_idx ON audit_event (at DESC);
