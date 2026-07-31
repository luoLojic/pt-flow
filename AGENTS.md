# Repository Guidelines

## Project Structure & Module Organization

This is a Rust 2024 workspace with a React/TypeScript frontend.

- `crates/pt-flow-core`: units, time, shared state, and three-valued logic.
- `crates/pt-flow-config`: configuration models, JSON Schema, and validation.
- `crates/pt-flow-db`: SQLite migrations, sessions, and runtime persistence.
- `crates/pt-flow-site` / `pt-flow-downloader`: external service adapters.
- `crates/pt-flow-engine`: search, submission, reconciliation, scheduling, and deletion rules.
- `crates/pt-flow-web`: Axum API, authentication, scheduler, and embedded frontend host.
- `frontend/src/pages`: page components; shared frontend code lives in `frontend/src`.
- `.github/`: CI, dependency updates, and contribution templates.
- `docs/`: release procedures. Stable parser samples belong in `*/tests/fixtures`.

Runtime state belongs in `data/`; generated output belongs in `target/`, `frontend/dist/`, and `frontend/node_modules/`. These paths remain untracked.

## Build, Test, and Development Commands

- `cd frontend && npm ci && npm run build`: install pinned dependencies, type-check, and build assets. Run this before compiling `pt-flow-web`, which embeds `frontend/dist`.
- `cargo test --workspace --locked`: run all Rust tests.
- `cargo fmt --all -- --check`: verify Rust formatting.
- `cargo clippy --workspace --all-targets -- -D warnings`: require warning-free Rust.
- `cargo build --release --locked -p pt-flow-web`: build the production executable.
- `cargo run -p pt-flow-web -- --data-dir ./data`: run locally after building the frontend.
- `cd frontend && npm run dev`: start Vite development mode.

## Coding Style & Naming Conventions

Use `rustfmt` defaults, `snake_case` functions/modules, and `PascalCase` types. TypeScript uses two-space indentation, `PascalCase.tsx` components, and `camelCase` identifiers. Keep protocol parsing in adapters and orchestration in `pt-flow-engine`. User-facing errors and UI text are Simplified Chinese.

## Testing Guidelines

Place focused tests beside implementation with descriptive `snake_case` names and `#[tokio::test]` for async cases. Add regression coverage for concurrency, reconciliation, deletion safety, migrations, and parsers. Use mocks, fixtures, and temporary SQLite databases only; never contact a real tracker or downloader. Run the full CI command set and `npm audit --registry=https://registry.npmjs.org` before release.

## Commits & Pull Requests

Use Conventional Commits, such as `fix: prevent duplicate torrent claims` or `docs: update deployment guide`. Keep commits scoped. PRs must describe behavior and risk, list verification, link issues, and include screenshots for visible UI changes. Agents must not push, publish, tag, or modify remotes unless explicitly authorized.

## Security & Licensing

Never commit `data/`, `.env`, credentials, private addresses, database files, logs, or usable download URLs. Examples must contain inert placeholders. Treat qBittorrent's `pt-flow` category as deletion authorization. Contributions are released under PolyForm Noncommercial 1.0.0; see `LICENSE`, `SECURITY.md`, and `CONTRIBUTING.md`.
