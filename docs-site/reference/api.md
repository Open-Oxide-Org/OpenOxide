# API Reference

All API endpoints are defined in `src/routes/api.rs` and served under `/api`.

## Authentication

Protected `/api/v1/*` routes use `ApiGuard` (`src/http/guards.rs`) with bearer tokens issued under **Settings → API Tokens**:

```http
Authorization: Bearer <your-api-token>
```

Tokens are stored as SHA-256 hashes only (`api_tokens.token_hash`). `last_used_at` is updated at most once per minute.

## Public Endpoints

| Method | Path | Notes |
| --- | --- | --- |
| `GET` | `/up` | Unauthenticated healthcheck endpoint (root router) |
| `GET` | `/api/version` | Legacy endpoint; currently returns `{ "laravel": "<version>" }` |
| `GET` | `/api/v1/version` | Currently returns `{ "laravel": "<version>" }` |
| `POST` | `/api/webhooks/github` | Rate-limited (`120/min/IP`), HMAC `X-Hub-Signature-256` |
| `POST` | `/api/webhooks/gitlab` | Rate-limited (`120/min/IP`), `X-Gitlab-Token` |
| `POST` | `/api/webhooks/gitea` | Rate-limited (`120/min/IP`), `X-Gitea-Signature` or `X-Hub-Signature-256` |
| `POST` | `/api/webhooks/bitbucket` | Rate-limited (`120/min/IP`), `X-Hub-Signature` |

*(Webhook routes are also mounted at `/webhooks/{provider}` on the web router with CSRF disabled.)*

## Authenticated `/api/v1` Endpoints

| Method | Path | Rate Limit | Handler |
| --- | --- | --- | --- |
| `GET` | `/api/v1/deployments` | — | `deployments::api_list` |
| `GET` | `/api/v1/deployments/{deployment}` | — | `deployments::api_get` |
| `POST` | `/api/v1/services/{service}/deployments` | `30/min/user` | `deployments::api_deploy` |
| `POST` | `/api/v1/services/{service}/deploy` | `30/min/user` | `deployments::api_deploy` (alias) |
| `POST` | `/api/v1/deployments/{deployment}/cancel` | — | `deployments::api_cancel` |
| `GET` | `/api/v1/schedules/{schedule}` | — | `schedules::api_get` |
| `POST` | `/api/v1/schedules/{schedule}/run` | — | `schedules::api_run` |

## Example

```sh
curl -fsS -H "Authorization: Bearer $OPENOXIDE_TOKEN" \
  https://panel.example.com/api/v1/deployments
```
