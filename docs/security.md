# Security model

HomeOps holds a map of your infrastructure, so treat it as sensitive. The design goal is that
a compromised HomeOps instance can **read** inventory but cannot **change** anything.

## What HomeOps reads, and what it never reads

- **Kubernetes:** get/list/watch through the `homeops-observer` role. Secrets, Events, Leases
  and Endpoints are never watched. ConfigMaps and unmapped kinds are watched as metadata only.
  Pod specs are stored without `env` values. Secret references are kept by name only and
  marked *not verified*.
- No `pods/exec`, `pods/log`, `nodes/proxy`, and no write verbs. There is no shell access of
  any kind.
- Databases (later milestones) will use read-only, least-privilege accounts, a fixed and
  version-aware query registry, and no arbitrary SQL from AI. Nothing is ever killed, altered
  or restarted automatically.

## Authentication

| Who | How | Stored as |
|---|---|---|
| People | Username + password | argon2id hash |
| People (session) | `homeops_session` cookie: HttpOnly, SameSite=Strict, Secure when configured; 12 h server-side TTL | SHA-256 of the session secret |
| Automation / MCP | `Authorization: Bearer hop_…`, scoped, optional expiry, revocable | SHA-256 of the token |

- The first admin is created with a one-time setup token. It is printed to the log only while
  no user exists.
- Login is rate-limited per username, and unknown usernames take the same time as wrong
  passwords.
- Cookie-authenticated mutations require the `x-homeops-csrf` header, which a cross-site form
  cannot send.

## Authorization

| Role | Scopes |
|---|---|
| viewer | `inventory:read` |
| operator | `inventory:read` (operations arrive in a later phase) |
| admin | all: `inventory:read`, `audit:read`, `tokens:manage` |

Tokens carry an explicit subset of scopes. Give AI agents `inventory:read` only.

## MCP

- Bearer tokens only; cookies are ignored on `/mcp`.
- `Host` header allow-list (DNS-rebinding protection).
- 120 calls per minute per token.
- Every call is audited.

## Transport and browser

- Serve over HTTPS in production, through an Ingress or reverse proxy, and set
  `HOMEOPS_COOKIE_SECURE=true`.
- Responses carry:
  - CSP `default-src 'self'` with `frame-ancestors 'none'`
  - `X-Frame-Options: DENY`
  - `X-Content-Type-Options: nosniff`
  - `Referrer-Policy: no-referrer`
- Errors are RFC 9457 problem documents and do not include internal details.

## Reporting vulnerabilities

See [SECURITY.md](../SECURITY.md).
