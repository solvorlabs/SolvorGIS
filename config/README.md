# Environment configuration

`development.toml`, `staging.toml` and `production.toml` hold non-secret settings for the
hosted API (`SOLVOR_ENV` selects one) and defaults for desktop builds. Front-end builds use the
matching Vite modes (`apps/web/.env.<mode>`). Secrets are never committed; each config names the
environment variable that supplies them.
