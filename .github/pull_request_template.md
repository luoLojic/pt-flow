## 变更说明

说明解决的问题、用户可见行为和不在本次范围内的内容。

## 验证

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo test --workspace --locked`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cd frontend && npm run build`
- [ ] 未连接真实 PT 站点或下载器

## 安全与兼容性

- [ ] 未提交 Cookie、Token、密码、数据库、日志或真实站点响应
- [ ] 配置、数据库迁移和 README 已按需更新
- [ ] UI 变化已附截图，破坏性变化已明确说明
