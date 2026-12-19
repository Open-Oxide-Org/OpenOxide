# First Application Deployment

This guide walks through deploying your first application using verified OpenOxide workflows.

## 1. Create a Project and Environment

1. Sign in to the OpenOxide panel.
2. Open **Projects** and create a new project.
3. Inside the project, select or create an environment (e.g., `production`). You can manage shared encrypted environment variables per environment.

## 2. Create a Service

Choose **New Service** and select a source:
- **Git repository** (public URL or connected Git provider: GitHub, GitLab, Gitea, Bitbucket)
- **Drop** (upload an archive up to 100 MB directly to `/services/{service}/drop`)
- **Prebuilt Docker image**
- **Compose / Swarm stack**
- **Database** (PostgreSQL, MySQL, MariaDB, MongoDB, Redis, libSQL)

## 3. Select a Build Strategy

For application sources, OpenOxide supports 6 builders verified in `src/services/deploy/plan.rs`:

- **Dockerfile** (default if unset)
- **Nixpacks**
- **Railpack**
- **Heroku buildpacks**
- **Paketo buildpacks**
- **Static site**

## 4. Configure Ports, Domains & Environment

- Add exposed container ports, mounts/volumes, and optional domains (routed via Traefik on the managed server).
- Add encrypted environment variables (or reference secrets from a configured Vault provider).

## 5. Deploy & Watch Logs

1. Click **Deploy** (queues a `DeployService` job via `POST /services/{service}/deploy`).
2. Watch live streaming build output in the deployment view (delivered over Reverb and persisted to file logs under `OPENOXIDE_LOG_DIR`).
3. If needed, cancel an active deployment or roll back from a previous deployment entry (`POST /deployments/{deployment}/rollbacks`).

## 6. Optional: Enable Git Webhooks

Configure webhooks pointing to:
- `/webhooks/github` (`X-Hub-Signature-256`)
- `/webhooks/gitlab` (`X-Gitlab-Token`)
- `/webhooks/gitea` (`X-Gitea-Signature` or `X-Hub-Signature-256`)
- `/webhooks/bitbucket` (`X-Hub-Signature`)
