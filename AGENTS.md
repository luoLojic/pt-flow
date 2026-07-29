# Repository Guidelines

## Project Structure & Module Organization

This repository is a Rust 2024 workspace with a React/TypeScript frontend.

- `crates/pt-flow-core`: shared state, units, and three-valued logic.
- `crates/pt-flow-config`: configuration models, schema, and validation.
- `crates/pt-flow-db`: SQLite migrations and persistence.
- `crates/pt-flow-site`, `pt-flow-downloader`: external service adapters.
- `crates/pt-flow-engine`: search, submission, scheduling, and deletion rules.
- `crates/pt-flow-web`: Axum API and embedded frontend host.
- `frontend/src/pages`: page-level React components; shared code lives directly under `frontend/src`.
- `*/tests/fixtures`: stable parser and configuration fixtures.

Runtime state belongs in `data/`; build output belongs in `target/` and `frontend/dist/`. These paths must remain untracked.

## Build, Test, and Development Commands

- `cargo fmt --all`: format all Rust crates.
- `cargo test --workspace`: run unit, async, integration, and documentation tests.
- `cargo clippy --workspace --all-targets -- -D warnings`: enforce warning-free Rust code.
- `cd frontend && npm ci && npm run build`: install pinned frontend dependencies, type-check, and build assets.
- `cd frontend && npm run dev`: run the Vite development server.
- `cargo build --release --locked -p pt-flow-web`: create the production executable with embedded frontend assets.
- `cargo run -p pt-flow-web -- --data-dir ./data`: run locally after building frontend assets.

## Coding Style & Naming Conventions

Use `rustfmt` defaults and idiomatic Rust naming: `snake_case` functions/modules, `PascalCase` types, and descriptive error context in Chinese where user-facing. TypeScript uses two-space indentation, `PascalCase.tsx` page/component files, and `camelCase` local identifiers. Keep site-specific parsing inside site adapters and downloader-specific behavior inside downloader adapters.

## Testing Guidelines

Place focused Rust tests beside implementation using descriptive `snake_case` names and `#[tokio::test]` for async behavior. Add regression tests for scheduler, deletion-order, persistence, and parser changes. Use mocks and temporary SQLite files; never connect tests to a real tracker or downloader. Run the full Rust checks and frontend build before committing.

## Commit & Pull Request Guidelines

History uses Conventional Commit prefixes, for example `fix: harden deletion ordering` and `feat: add site support`. Keep commits scoped and do not mix unrelated user changes. Pull requests should explain behavior changes, list verification commands, link relevant issues, and include screenshots for visible UI changes.

## Security & Configuration Tips

Never commit `data/`, `.env`, cookies, API tokens, passwords, database files, or logs. Update `config.example.json` or `.env.example` only with inert placeholder values. Treat assignment to the qBittorrent `pt-flow` category as authorization for managed deletion.
