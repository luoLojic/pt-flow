# Release Checklist

This checklist prepares a tagged source release. It intentionally stops before pushing; the maintainer performs all remote operations.

## 1. Repository hygiene

- Confirm `git status --short` is clean.
- Confirm `data/`, `.env`, databases, logs, audit reports, `target/`, `frontend/dist/`, and `node_modules/` are ignored.
- Search tracked files and Git history for Cookie, Token, password, passkey, private IP, user-home paths, and temporary download URLs.
- Review `git diff <previous-tag>...HEAD` before tagging.

If a real secret ever entered Git history, deleting it from the latest commit is insufficient: revoke/rotate it first, then rewrite history before publication.

## 2. Version and documentation

- Update workspace and frontend versions together.
- Move relevant `CHANGELOG.md` entries from `Unreleased` into the release version and date.
- Confirm README compatibility notes, supported sites/downloaders, migrations, and known limitations.
- Confirm `LICENSE`, Cargo metadata, package metadata, and container labels agree.

## 3. Verification

```bash
cd frontend
npm ci
npm run build
cd ..

cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release --locked -p pt-flow-web
cd frontend && npm audit --registry=https://registry.npmjs.org
```

Validate `config.example.json`, build the Docker image when Docker is available, and test startup with an empty temporary data directory. Never use a real tracker or downloader for release tests.

## 4. Local release preparation

```bash
git tag -s v0.1.0 -m "pt-flow v0.1.0"
git archive --format=tar.gz --prefix=pt-flow-v0.1.0/ -o pt-flow-v0.1.0-source.tar.gz v0.1.0
```

Generate SHA-256 checksums for source archives and binaries. Review tag contents before the maintainer pushes commits, tags, images, or release assets.
Binary archives must include `LICENSE`, `README.md`, and the relevant changelog entry alongside the executable.
