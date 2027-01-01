# AGENTS.md

AIME: local-first, agent-based Gmail desktop client (Tauri). Local vector index for semantic search; email content reaches the embedding server only transiently.

## Commands (Taskfile, `task` lists all)

- `task db:up` + `task dev:backend`: Go API against Docker Postgres
- `task dev:frontend`: Tauri app. Web-only: `cd deployables/frontend && pnpm dev`
- `task test`, `task lint`, `task fmt:check`, `task fmt:backend`, `task fmt:frontend`, `task build`

## Layout

- `deployables/backend/` Go, module `github.com/rapierxbox/aime/backend`. Entry `cmd/server/main.go`, packages in `internal/`. Migrations in `cmd/server/migrations/`, goose format. `APP_ENV` must be `dev`, `int` or `prod`.
- `deployables/frontend/src/` React 19, TS, Vite, pnpm only. Zustand stores, no router. Add a page: new variant in `lib/NavigationStore.ts` + entry in `pageMap` in `App.tsx`. shadcn/ui in `components/ui/`, pages in `components/page/`. `@/` = `src/`.
- `deployables/frontend/src-tauri/` Rust Tauri shell.
- `deploy/` Compose, Grafana, Prometheus. `ansible/` deploy playbooks.

## UI

Prefer no rounded corners. Panels separated by 1px `border-border` lines, no shadows. Grey/white, Zed-like. Dividers use `bg-border`.

## Code
Use Functional, Type-First code. Prefer a robust and pretty solution over a hack.
Only necessary comments.
SQLx tests dont work in the sandbox.
Prefer UI features over Text templating.
