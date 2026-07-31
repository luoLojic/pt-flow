# Changelog

All notable changes to this project will be documented in this file. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow Semantic Versioning where practical during the `0.x` development phase.

## [Unreleased]

### Added

- Public-release documentation, CI configuration, security policy, contribution guide, and release checklist.
- PolyForm Noncommercial 1.0.0 licensing metadata.

### Security

- Docker Compose now requires an explicit administrator password instead of silently using the default password.
- Removed React Router after npm advisories reported overlapping high-severity vulnerabilities; the application now uses its small built-in history router.
- Normalized npm lockfile download URLs to the official npm registry.

## [0.1.0] - 2026-07-31

### Added

- M-Team and CarPT torrent search and Free/2xFree normalization.
- qBittorrent connectivity, submission, managed category, limits, and disk reclamation.
- Automatic rules, permanent deduplication, pending-add reconciliation, deletion preview, sorting, and failure breaker.
- React administration interface, SQLite persistence, configuration validation, Docker deployment, and Windows/Linux source deployment documentation.

### Security

- Argon2id administrator password hashing, persistent sessions, authentication version invalidation, redacted configuration responses, and external request timeouts.
