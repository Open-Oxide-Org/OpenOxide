# push_relay

A small, stateless HTTP service that forwards OpenOxide panel notifications to phones through
FCM (Android) and APNs (iOS). It has no database, never sees panel tokens, and does not log device
tokens or message text.

A push token only works with the Firebase project and Apple developer account the app was built
with, so a self-hosted relay serves a self-built copy of the mobile app.

## Run

```sh
cargo run --release -p push_relay
# or, from the repository root
docker build -f crates/push_relay/Dockerfile -t openoxide-push-relay .
docker run -p 8787:8787 --env-file relay.env openoxide-push-relay
```

It speaks plain HTTP; put a TLS proxy in front of it. Then set `PUSH_RELAY_URL` (and
`PUSH_RELAY_AUTH_TOKEN`) on the panel.

## Environment

| Variable | Meaning |
| --- | --- |
| `PUSH_RELAY_LISTEN` | Address to listen on. Default `0.0.0.0:8787`. |
| `PUSH_RELAY_AUTH_TOKEN` | Require `Authorization: Bearer <token>`. Without it anyone who reaches the relay can send. |
| `PUSH_RELAY_RATE_LIMIT` | Messages per minute per client address. Default 600. |
| `PUSH_RELAY_TRUST_PROXY` | `true` to take the client address from `X-Forwarded-For`; only behind a proxy that sets it. |
| `FCM_SERVICE_ACCOUNT_JSON` | The Firebase service account JSON, or a path to it. |
| `FCM_PROJECT_ID` | Overrides the service account's `project_id`. |
| `APNS_KEY_ID`, `APNS_TEAM_ID`, `APNS_BUNDLE_ID` | From the Apple developer account. |
| `APNS_PRIVATE_KEY_PEM` | The `.p8` key's contents; literal `\n` is accepted. |
| `APNS_SANDBOX` | `true` for development builds of the app. |

A platform without credentials stays off and the relay still starts.

## API

`GET /health` answers `{"status":"ok","fcm":bool,"apns":bool}`.

`POST /v1/send` takes one message or `{"messages":[...]}` with up to 100:

```json
{
  "platform": "fcm",
  "token": "<device token>",
  "title": "Deployment #4 failed",
  "body": "The build exited with 1.",
  "data": { "route": "/logs/4?kind=deployment", "deployment_id": 4 },
  "collapse_key": "notification-12"
}
```

`data` accepts `route`, `notification_id`, `deployment_id`, `service_id`, `server_id` and
`installation_id`; anything else is dropped.

```json
{ "results": [{ "index": 0, "status": "sent", "success": true, "invalid_token": false }] }
```

`status` is `sent`, `invalid_token`, `not_configured`, `invalid` or `failed`. Forget a token when
`invalid_token` is true. The response is 200 with per-message results, except 503 when no message's
platform is configured, 422 for unusable input, 401 for a bad bearer token and 429 over the limit.
