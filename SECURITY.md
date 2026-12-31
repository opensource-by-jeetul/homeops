# Security policy

## Reporting a vulnerability

Please **do not open a public issue.** Report privately through GitHub:
**Security → Report a vulnerability** on this repository.

Include affected versions, reproduction steps and impact. You will get an acknowledgement
within 7 days. We aim to release a fix within 30 days for high-severity issues and will
credit you unless you prefer otherwise.

## Supported versions

Before 1.0, only the latest release and `master` receive security fixes.

## Scope

In scope:

- authentication and authorization bypass
- token or session leakage
- any way to make HomeOps read Secrets or write to infrastructure with the default role
- SQL injection
- XSS/CSRF in the UI
- MCP authorization flaws

The threat model is in [docs/security.md](docs/security.md).
