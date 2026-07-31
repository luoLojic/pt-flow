# Contributing to pt-flow

感谢你改进 pt-flow。提交代码前请先阅读 [AGENTS.md](AGENTS.md) 中的仓库结构、安全边界和测试约定。

## 开发环境

- Rust 1.93.1（MSVC 或 GNU/Linux toolchain）
- Node.js 22.x 与 npm
- Git

```bash
cd frontend
npm ci
npm run build
cd ..
cargo test --workspace --locked
```

Rust 二进制会嵌入 `frontend/dist`，因此首次构建 Web crate 前必须先完成前端构建。

## 修改约定

- Rust 使用 `rustfmt` 默认格式，TypeScript 使用现有两空格风格。
- 站点解析留在 `pt-flow-site`，下载器协议留在 `pt-flow-downloader`，业务编排留在 `pt-flow-engine`。
- 修复必须包含能复现问题的回归测试。
- 测试只能使用 mock、fixture 和临时 SQLite 数据库，禁止连接真实 PT 站点或下载器。
- 不得提交 Cookie、Token、密码、真实站点响应、下载链接、数据库、日志或 `data/`。

## 提交前检查

```bash
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets -- -D warnings
cd frontend && npm run build
```

提交信息使用 Conventional Commits，例如 `fix: prevent duplicate torrent claims`。Pull Request 应说明行为变化、验证命令和风险；可见界面变化请附截图。

贡献内容将按项目的 [PolyForm Noncommercial 1.0.0](LICENSE) 许可证发布。请确认你有权提交相关代码和测试数据。
