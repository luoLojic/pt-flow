# pt-flow

`pt-flow` 是一个面向单用户、自托管 PT 场景的自动选种、下载器提交和磁盘空间回收服务。它通过站点接口检索促销种子，按规则筛选后提交到下载器，并保存永久去重记录。

> 当前版本为 `0.1.0`。已经实现 **M-Team / CarPT + qBittorrent** 自动下载和磁盘回收执行链。Transmission、ruTorrent 仍在规划中，配置界面中出现这些选项不代表相应后端已经可用。

> 本项目采用 [PolyForm Noncommercial 1.0.0](LICENSE)：允许个人、学习、研究、公益组织和其他非商业用途使用、修改和分发，但不允许商业用途。由于包含非商业限制，它属于“源码可用（source-available）”，不属于 OSI 定义的开源软件。

项目仍处于 `0.1.x` 阶段，配置和数据库迁移会尽量保持兼容，但尚不承诺稳定 API。升级前请备份完整数据目录并阅读 [CHANGELOG.md](CHANGELOG.md)。

## 功能

### 已实现

- 单管理员登录，密码使用 Argon2id 哈希保存。
- SQLite 持久化 Session，服务重启后登录状态可继续使用；修改管理员密码会立即注销全部旧会话。
- 严格的版本化 `config.json`、JSON Schema 校验、语义校验和原子写入；Web 保存与启动读取使用同一套校验。
- M-Team 官方 API Token 接入：
  - 分别按 `FREE`、`_2X_FREE` 条件分页检索并合并去重，避免在普通种子中碰运气；
  - 识别 `Free`、`2xFree`、促销截止时间和全站促销；
  - 重叠促销优先保留 `2xFree`；同类型促销采用较晚的已知截止时间；
  - 无时区时间按 UTC+8 解析，并允许 5 分钟站点/本机时钟偏差；
  - 大小或 H&R 字段缺失时保持“未知”，规则依赖未知字段时安全拒绝自动下载；
  - 获取 `.torrent` 文件。
- CarPT Cookie 接入：
  - Cookie 连通性测试和失效识别；
  - 分别检索 `Free`、`2xFree` 并合并去重；
  - 只依据结果行中的明确促销标记识别 Free；缺少标记时不会猜测；
  - 严格解析体积、发布时间、促销剩余时间、H&R 和做种/下载统计，避免把“3天前”等发布时间误认作促销剩余时间；
  - 获取 `.torrent` 文件并复用自动筛选、下载器提交和永久去重流程。
- qBittorrent 4.2+ Web API 接入：
  - 登录和连接检查；
  - 读取版本、累计上传量和磁盘剩余空间；
  - 提交种子、保存路径、全局限速和单种限速；
  - 未配置全局限速时保留 qBittorrent 现有限速，不会将其意外清零；
  - 使用 `pt-flow` 分类标记受管任务；
  - 查询受管任务、实时删除指标及未完成数量；
  - 同时删除任务和数据文件，并复查删除结果。
- 自动下载规则：
  - 固定只接受 `Free` 和 `2xFree`；
  - `免费剩余时间 >= 阈值` 或 `发布时间距现在 <= 阈值`；
  - 最小/最大体积；
  - 排除 H&R；
  - 最大同时下载数；
  - 保存路径和单种上传/下载限速。
- 自动调度、手动立即扫描、关键词检索和手动提交；同一下载器的到期任务会可靠排队，不会因锁竞争丢到下一个周期。
- 手动立即扫描被全局暂停、磁盘阈值、并发上限或配置变更阻止时，会返回并显示明确的跳过原因，不再以“0 个结果”伪装成正常完成。
- 同一站点账号的连接测试、检索、提交和自动扫描共享串行请求门禁，并遵守配置的请求间隔。
- 提交前磁盘空间检查和并发门禁。
- 站点级永久去重：`site_plugin_id + site_torrent_id`；数据库原子提交占位可阻止不同下载器并发添加同一站点种子。
- qBittorrent 接受添加请求后，以 5 次、每次间隔 300ms 的有限轮询确认任务可见，再以同一数据库事务写入管理记录和去重历史。
- 添加请求结果不明确时进入持久化“待确认”状态而不是立即累计确定失败；后续扫描按记录中的下载器、规则和 infohash 对账，迟到可见的任务会自动补齐管理记录与永久去重历史。
- 普通的同 infohash 已有任务只会被跳过，不会改写其原站点、规则或管理归属；只有匹配持久化待确认记录的任务可自动对账。
- 添加失败持久化，最多自动重试 3 次。
- 磁盘空间回收：
  - 剩余空间 `<=` 阈值时停止添加，按嵌套且/或表达式筛选候选；
  - 支持做种时间、大小、分享率、完成状态、上传速度和累计上传量；
  - 做种时间同时满足自然经过时间与下载器实际做种时间；
  - 首次观察到任务完成时持久化完成时间，可在 qBittorrent 缺少 `completion_on` 时作为安全后备；
  - 多级排序、缺失指标排末、只接受明确为真的三值结果；
  - `pt-flow` 分类即代表托管授权；自动接管手工放入该分类的已有任务；
  - 分类、数据库归属、表达式和删除前实时状态四重复核；
  - 每次尝试后重新读取空间，恢复到阈值以上立即停止删除；
  - 配置 revision 在每个破坏性操作前复核；关闭自动任务、停用下载器/删除策略或修改配置后，旧流程不会继续删除后续候选；
  - 删除失败滚动 24 小时达到 3 次后持久化全局暂停，可由管理员手工恢复。
- 只有复查明确看到任务仍存在时才算确定删除失败；复查返回 400/403/API 错误等无法确认结果的情况会停止本轮，但不进入删除熔断。
- 下载器网络中断、超时、认证失败、限流或 5xx 不计入删除失败熔断；连接中断会停止该实例本轮回收，不影响其他实例。
- 按“下载器重连检查间隔”周期同步启用下载器的受管任务状态，即使磁盘空间正常或系统处于删除全局暂停，也能尽早保存首次观察完成时间。
- 下载器列表并发探测所有启用实例，单实例总超时 45 秒；停用实例不会发起网络请求。
- 删除策略只读命中预览，显示实际指标、条件结果和缺失数据，不会执行删除。
- 自动扫描和提交结果审计。
- 简体中文 Web 界面：仪表盘、种子检索、站点、下载器、自动下载规则、删除策略配置、系统设置和管理员密码。
- 种子检索时间按系统设置中的 IANA 时区展示；无效浏览器时区支持时回退到本机时区。

### 尚未实现

- Transmission、ruTorrent 下载器适配器。
- 受管种子实时列表、暂停/继续/删除操作和完整审计日志页面。

未实现的站点或下载器会返回明确错误，不会静默假装执行。

## 技术路线

```text
React + TypeScript + Ant Design
             |
             | 生产构建后嵌入 Rust 二进制
             v
Axum Web/API + tower-sessions
             |
             v
Supervisor / Scan Flow / Rule Filter
       |                         |
       v                         v
SitePlugin                 Downloader
M-Team / CarPT             qBittorrent
       \                         /
        +---- config.json ------+
        +---- SQLite / WAL -----+
```

- 后端：Rust 2024 Edition、Tokio、Axum、Reqwest、Serde、SQLx。
- 前端：React 19、TypeScript、Vite、Ant Design、TanStack Query。
- 配置：`config.json` 是唯一配置源；支持停机编辑和 Web 修改。
- 运行数据：SQLite WAL 保存管理员、Session、受管种子、永久去重、重试和审计。
- 前端交付：Vite 产物通过 `rust-embed` 编译进 `pt-flow-web`，生产环境只运行一个进程。
- 并发隔离：每个下载器使用独立流程锁；同一下载器内的扫描、提交、预览、状态同步和回收可靠排队，不同下载器可并行且故障互不阻塞。调度器对同一任务去重，避免慢任务堆积。
- 站点保护：以站点账号 ID 为键共享请求门禁，手工操作和后台规则不会并发轰击同一账号；操作结束后再计算下一次允许请求时间。
- 外部请求：qBittorrent、M-Team 和 CarPT 均配置 10 秒连接超时和 45 秒总请求超时。
- 一致性：达到规则并发上限后不再请求站点；提交占位、待确认状态、管理记录和站点下载历史支持崩溃后幂等对账。
- 可信边界：手动提交 API 只接受规则 ID 和种子 ID；规范化种子字段来自服务端 10 分钟检索缓存，不信任浏览器回传的促销、大小或 H&R 数据。
- 安全边界：普通配置 API 始终脱敏 Token、Cookie 和下载器密码。

Workspace 分层：

```text
crates/pt-flow-core        基础单位、时间和三值逻辑
crates/pt-flow-config      配置模型、Schema、校验和原子写入
crates/pt-flow-db          SQLite、迁移、Session 和运行记录
crates/pt-flow-site        站点插件接口和 M-Team 实现
crates/pt-flow-downloader  下载器接口和 qBittorrent 实现
crates/pt-flow-engine      检索、过滤、提交、重试和调度流程
crates/pt-flow-web         Axum API、认证和嵌入式前端
frontend/                  React 管理界面
```

## 使用方法

### 1. 启动与登录

服务默认读取 `/data`；源码运行时建议显式指定项目内的 `data` 目录：

```text
http://127.0.0.1:8087
```

首次登录账号：

```text
用户名：admin
密码：adminadmin
```

建议在首次创建数据库前通过 `PT_FLOW_ADMIN_PASSWORD` 设置至少 8 位的初始密码。数据库创建后，该环境变量不会覆盖现有密码。

### 2. 配置 M-Team

进入“站点账号”并添加：

- 站点：M-Team；
- 地址：`https://api.m-team.cc`；
- 凭据：M-Team 官方 API Token；
- 最大扫描页数和请求间隔按需要设置。

### 3. 配置 qBittorrent

先在 qBittorrent 中启用 Web UI，然后进入“下载器”添加：

- 地址：例如 `http://127.0.0.1:8080`；
- Web UI 用户名和密码；
- 默认保存路径；
- 磁盘剩余空间阈值；
- 可选的单种默认限速。

保存路径必须是 **qBittorrent 所在环境能够识别的路径**。例如 qBittorrent 在另一个容器内时，应填写其容器内下载路径，而不是 `pt-flow` 容器路径。

qBittorrent 的 `free_space_on_disk` 只反映其默认保存路径所在文件系统。下载器默认路径以及规则覆盖的保存路径必须位于同一文件系统；否则 pt-flow 无法根据 qBittorrent 当前接口可靠判断目标磁盘空间。

### 4. 创建自动下载规则

进入“自动下载”创建规则，绑定站点账号和下载器。规则保存并启用后：

- 全局“自动任务”开启时，后台按扫描间隔自动执行；
- 点击循环箭头按钮可立即扫描；
- 达到最大未完成任务数时，本轮不会访问站点；
- 磁盘剩余空间小于或等于阈值时不会添加。

### 5. 检索和手动提交

进入“种子检索”：

1. 选择站点和规则；
2. 输入关键词或留空；
3. 查看促销、体积、发布时间、H&R、做种数和规则判定；
4. 对符合规则的种子点击下载按钮。

手动提交仍会执行永久去重、磁盘空间、并发和规则检查。
检索结果在服务端保留 10 分钟；超时后提交会提示重新检索。浏览器不能通过修改请求中的促销、大小或 H&R 字段绕过规则，因为提交接口不接收这些字段。

### 6. 配置磁盘空间回收

1. 在“下载器”中设置剩余空间阈值。只有实际剩余空间 `<=` 阈值才会触发删除。
2. 在“删除策略”中为该下载器创建并启用唯一策略，配置候选表达式和多级排序。
3. 保存后先点击“命中预览（不会删除）”，检查候选顺序、每项指标和三值判断。
4. 自动任务启用时，系统按“删除检查间隔”检查空间；每次实际删除尝试之间按“候选处理间隔”等待。

删除操作会同时删除 qBittorrent 任务和数据文件。将任务放入 qB 的 `pt-flow` 分类，即表示授权 pt-flow 按删除策略管理该任务；这包括项目自动添加的种子，以及用户手工改为该分类的原有种子。只读预览会显示这些任务但不改数据库，实际回收时会为手工分类任务补建管理记录。系统仍会在删除前严格复核：分类为 `pt-flow`、活动管理记录存在、完整表达式明确为真、实时状态仍通过。移出 `pt-flow` 分类的任务不会被接管或删除。

删除表达式没有隐藏的“仅已完成”保护；如需禁止删除未完成任务，应显式加入“是否完成 = 是”。指标缺失、空表达式和未知结果始终不会删除。

预览表的“顺序”是完整排序结果中的全局位置，翻页后不会从 1 重新计数。下载器在删除过程中离线时，本轮回收会停止并显示离线状态；这类连接故障不会增加 24 小时删除失败计数。

如果在回收执行中关闭自动任务、停用下载器或删除策略，或保存了任何新配置，系统会在下一个候选开始前停止旧流程。已经发送给 qBittorrent 的单次删除请求无法撤回，但后续候选不会继续处理。

## Windows 源码部署

### 环境

- Windows 10/11 或 Windows Server 2019+。
- Git。
- Rust `1.93.1`，MSVC toolchain。
- Visual Studio 2022 Build Tools，安装“使用 C++ 的桌面开发”。
- Node.js `22.x` 和 npm。

安装 Rust：

```powershell
winget install Rustlang.Rustup
rustup toolchain install 1.93.1
rustup default 1.93.1-x86_64-pc-windows-msvc
```

确认工具链：

```powershell
rustc --version
cargo --version
node --version
npm.cmd --version
```

### 构建

在项目根目录执行：

```powershell
cd C:\path\to\pt-flow

cd frontend
npm.cmd ci
npm.cmd run build

cd ..
cargo build --release --locked -p pt-flow-web
```

必须先构建前端，再构建 Rust；Rust 会把 `frontend/dist` 嵌入二进制。

### 启动

```powershell
cd C:\path\to\pt-flow
New-Item -ItemType Directory -Force .\data | Out-Null

# 可选：仅首次创建数据库前取消下一行注释并设置初始密码。
# $env:PT_FLOW_ADMIN_PASSWORD = '请替换为至少8位的初始密码'
$env:RUST_LOG = 'pt_flow=info,pt_flow_web=info'
.\target\release\pt-flow-web.exe --data-dir .\data
```

停止服务：在前台窗口按 `Ctrl+C`。

开发模式可使用：

```powershell
cd frontend
npm.cmd run build
cd ..
cargo run -p pt-flow-web -- --data-dir .\data
```

如需前后端热更新，可分别启动后端和 Vite：

```powershell
# 终端 1
cargo run -p pt-flow-web -- --data-dir .\data

# 终端 2
cd frontend
npm.cmd run dev
```

开发页面为 `http://127.0.0.1:5173`，`/api` 会代理到 `8087`。

## Linux 源码部署

### 环境

- x86_64 或 ARM64 Linux；建议 Debian 12 / Ubuntu 22.04+。
- Rust `1.93.1`。
- Node.js `22.x` 和 npm。
- C/C++ 编译工具、CMake、pkg-config 和 CA 证书。

Debian/Ubuntu 基础依赖：

```bash
sudo apt-get update
sudo apt-get install -y build-essential cmake pkg-config curl ca-certificates git
```

安装 Rust：

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
rustup toolchain install 1.93.1
rustup default 1.93.1
```

Node.js 可使用发行版包、NodeSource 或 nvm，最终确认版本为 22.x：

```bash
node --version
npm --version
```

### 构建与启动

```bash
cd /path/to/pt-flow

cd frontend
npm ci
npm run build

cd ..
cargo build --release --locked -p pt-flow-web

mkdir -p data
export PT_FLOW_ADMIN_PASSWORD='请替换为至少8位的初始密码'
export RUST_LOG='pt_flow=info,pt_flow_web=info'
./target/release/pt-flow-web --data-dir ./data
```

### systemd 示例

先把项目和已构建二进制放在 `/opt/pt-flow`，创建专用用户并准备数据目录：

```bash
sudo useradd --system --home /var/lib/pt-flow --shell /usr/sbin/nologin pt-flow
sudo install -d -o pt-flow -g pt-flow /var/lib/pt-flow
```

`/etc/systemd/system/pt-flow.service`：

```ini
[Unit]
Description=pt-flow
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=pt-flow
Group=pt-flow
WorkingDirectory=/opt/pt-flow
Environment=PT_FLOW_DATA_DIR=/var/lib/pt-flow
Environment=RUST_LOG=pt_flow=info,pt_flow_web=info
ExecStart=/opt/pt-flow/pt-flow-web
Restart=on-failure
RestartSec=5

[Install]
WantedBy=multi-user.target
```

首次初始化密码可临时加入 `Environment=PT_FLOW_ADMIN_PASSWORD=...`，首次登录并修改密码后应从 unit 中删除。

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now pt-flow
sudo systemctl status pt-flow
journalctl -u pt-flow -f
```

## Docker 镜像

仓库提供多阶段 `Dockerfile`。构建过程会安装前端依赖、构建前端、编译 Rust release 二进制，再复制到 Debian 精简运行镜像。

### 环境

- Docker Engine 24+ 或 Docker Desktop 4.x。
- Docker BuildKit；多架构构建需要 buildx。
- 构建阶段需要访问 npm registry、crates.io 和 Debian 软件源。
- 建议至少 4 GB 可用内存和 10 GB 可用磁盘。

### 构建本机架构镜像

```bash
cd /path/to/pt-flow
docker build --pull -t pt-flow:0.1.0 .
```

### 运行容器

```bash
docker volume create pt-flow-data

docker run -d \
  --name pt-flow \
  --restart unless-stopped \
  -p 8087:8087 \
  --add-host host.docker.internal:host-gateway \
  -e PT_FLOW_ADMIN_PASSWORD='请替换为至少8位的初始密码' \
  -e RUST_LOG='pt_flow=info,pt_flow_web=info' \
  -v pt-flow-data:/data \
  pt-flow:0.1.0
```

Windows PowerShell 对应命令：

```powershell
docker volume create pt-flow-data
docker run -d `
  --name pt-flow `
  --restart unless-stopped `
  -p 8087:8087 `
  --add-host host.docker.internal:host-gateway `
  -e PT_FLOW_ADMIN_PASSWORD='请替换为至少8位的初始密码' `
  -e RUST_LOG='pt_flow=info,pt_flow_web=info' `
  -v pt-flow-data:/data `
  pt-flow:0.1.0
```

查看状态和日志：

```bash
docker ps --filter name=pt-flow
docker logs -f pt-flow
curl http://127.0.0.1:8087/api/v1/health
```

容器内访问宿主机 qBittorrent 时，下载器地址通常应填写：

```text
http://host.docker.internal:8080
```

如果 qBittorrent 也使用 Compose，建议把两个服务放入同一 Docker 网络，并使用 qBittorrent 的服务名作为主机名。

### Docker Compose

Linux/macOS：

```bash
cp .env.example .env
# 编辑 .env，将 PT_FLOW_ADMIN_PASSWORD 改成随机长密码。
docker compose up -d --build
docker compose logs -f pt-flow
```

Windows PowerShell：

```powershell
Copy-Item .env.example .env
# 编辑 .env，将 PT_FLOW_ADMIN_PASSWORD 改成随机长密码。
docker compose up -d --build
docker compose logs -f pt-flow
```

Compose 配置不会再回退到默认管理员密码；未设置 `PT_FLOW_ADMIN_PASSWORD` 时会直接拒绝启动。

停止但保留数据：

```bash
docker compose down
```

删除 Compose 数据卷会永久删除配置、账号、Session 和去重历史，执行前必须备份：

```bash
docker compose down -v
```

### 多架构镜像

创建并初始化 buildx builder：

```bash
docker buildx create --name pt-flow-builder --use
docker buildx inspect --bootstrap
```

构建并推送 AMD64/ARM64 镜像：

```bash
docker login
docker buildx build \
  --platform linux/amd64,linux/arm64 \
  -t your-registry/pt-flow:0.1.0 \
  -t your-registry/pt-flow:latest \
  --push .
```

多架构构建需要 QEMU/binfmt 支持。Docker Desktop 通常已包含；原生 Linux 可按 Docker 官方 buildx 文档安装。

## 配置、数据和环境变量

数据目录包含：

```text
data/
├── config.json       站点、下载器、规则和系统配置
├── pt-flow.db        SQLite 主文件
├── pt-flow.db-wal    SQLite WAL（运行期间可能存在）
└── pt-flow.db-shm    SQLite 共享内存文件（运行期间可能存在）
```

环境变量：

| 变量 | 作用 | 默认值 |
| --- | --- | --- |
| `PT_FLOW_DATA_DIR` | 配置和数据库目录 | `/data` |
| `PT_FLOW_ADMIN_PASSWORD` | 仅首次创建管理员时使用 | `adminadmin` |
| `RUST_LOG` | Rust 日志过滤 | `pt_flow=info,pt_flow_web=info` |

命令行参数：

```bash
pt-flow-web --data-dir /path/to/data
pt-flow-web --check-config /path/to/config.json
```

配置校验示例：

```bash
cargo run -p pt-flow-web -- --check-config ./config.example.json
```

Web 修改配置时会使用临时文件、落盘和原子替换。手工编辑 `config.json` 前应先停止服务，且不得删除未知字段或改变 `version`。

系统设置中的 `web_bind` 和 `web_port` 会保存到配置文件，但监听器只在进程启动时创建，因此这两个字段需要重启 pt-flow 才会生效；其他通过 Web 保存的运行配置会立即供后续任务读取。

“下载器重连检查间隔”同时用于后台受管任务状态同步。同步只读取下载器状态，不执行删除；它负责尽早记录 qBittorrent 缺失 `completion_on` 时的首次观察完成时间。

## 安全建议

- `config.json` 当前会以明文保存站点 Token/Cookie 和下载器密码；不要提交到 Git。
- 普通配置 API 会脱敏凭据，但拥有数据目录读取权限的用户仍可看到明文。
- 首次启动后立即修改默认管理员密码。
- 修改密码会注销包括当前浏览器在内的全部已登录会话，需要使用新密码重新登录。
- 密码更新、认证版本递增和数据库 Session 清理位于同一事务；并发产生的旧认证版本会话也会在下一次 API 请求时失效。
- 不要把 8087 端口直接暴露到公网；远程访问时使用带 TLS 和访问控制的反向代理或 VPN。
- 限制数据目录和 Docker volume 的访问权限。
- 日志和审计不得手工加入 Token、Cookie、密码或临时下载链接。
- 公开 Issue、截图和发布包同样不得包含上述信息；漏洞报告流程见 [SECURITY.md](SECURITY.md)。

## 备份和恢复

最稳妥的方式是在服务停止后备份整个数据目录或 Docker volume。不要只复制 `pt-flow.db` 而遗漏仍在使用的 WAL 文件。

源码部署：

```bash
# 先停止 pt-flow
tar -czf pt-flow-data-backup.tar.gz data/
```

Docker named volume：

```bash
docker stop pt-flow
docker run --rm \
  -v pt-flow-data:/source:ro \
  -v "$PWD":/backup \
  alpine:3.21 \
  tar -czf /backup/pt-flow-data-backup.tar.gz -C /source .
docker start pt-flow
```

恢复时停止服务，用备份内容完整替换数据目录后再启动。

## 验证与开发检查

```bash
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo test --workspace --all-targets --locked
cargo clippy --workspace --all-targets -- -D warnings

cd frontend
npm ci
npm run build
npm audit --registry=https://registry.npmjs.org
```

Windows 下把 `npm` 改为 `npm.cmd`。

健康检查：

```bash
curl http://127.0.0.1:8087/api/v1/health
```

预期结果：

```json
{"status":"ok"}
```

## 故障排查

### 自动扫描没有添加种子

依次检查：

1. 系统设置中的自动任务总开关是否开启；
2. 站点、下载器和规则是否均启用；
3. 规则是否绑定正确的站点和下载器；
4. qBittorrent Web UI 地址和账号是否可达；
5. qBittorrent 剩余空间是否严格大于配置阈值，且所有保存路径是否与 qB 默认路径位于同一文件系统；
6. `pt-flow` 分类中的未完成任务数是否已达到并发上限；
7. 种子是否为 Free/2xFree，并满足时间、体积和 H&R 条件；
8. 该站点种子是否已经存在永久去重记录；
9. M-Team API 是否返回 401、429、502 等错误。

达到并发上限或磁盘阈值时，候选不会进入等待队列，也不会写入永久去重记录；条件恢复后可在后续扫描重新判断。

### qBittorrent 中看不到任务

- 确认 Web UI API 没有被反向代理拦截。
- 检查容器中的 `localhost` 是否误指向 `pt-flow` 容器自身。
- 查看 qBittorrent 的 `pt-flow` 分类。
- 检查保存路径是否是 qBittorrent 能识别的路径。
- qBittorrent 接受添加后，pt-flow 会短暂轮询确认；请求或确认结果不明确时不会盲目累计确定失败。下一轮遇到已经存在的 `pt-flow` 任务会自动补齐管理和去重记录。
- 自动补齐仅适用于站点种子、下载器、规则和 infohash 均匹配的持久化待确认记录；普通已有任务不会被改写归属。
- 在自动下载页面执行“立即扫描”，查看页面错误和服务日志。

### 磁盘空间没有自动回收

- 确认剩余空间已经小于或等于阈值；高于阈值时按设计不会删除。
- 确认下载器和删除策略均已启用，且策略表达式不为空。
- 在删除策略页面打开“命中预览”，确认存在结果为“候选”的受管任务，并核对“自动添加/手工分类”来源。
- 手工设置为 `pt-flow` 分类的任务会被自动接管；若不希望删除某个任务，请将它移出该分类。
- 指标显示“数据不足”时对应条件结果为未知，不会误删。
- 仪表盘显示“全局暂停”时，检查删除失败原因后点击“恢复所有任务”。
- 下载器离线、认证失败、超时、限流或服务端 5xx 会终止该实例本轮回收，但不会触发删除失败熔断；恢复连接后按调度间隔继续检查。
- 删除请求后若复查返回 400/403 或其他无法证明任务仍存在的错误，状态会显示为“空间未知/结果无法确认”，不会增加删除失败计数；请先检查 qBittorrent 后再等待下轮同步。
- 若刚刚停用策略但日志显示已完成一条删除，可能是该单次请求已在配置保存前发出；revision 守卫会阻止其后的候选继续删除。

### 修改监听地址或端口后没有立即变化

`web_bind` 和 `web_port` 是重启生效项。保存系统设置后停止并重新启动 pt-flow；服务会在启动时使用新地址创建监听器。修改端口后应同时更新 Docker 端口映射、反向代理和防火墙配置。

### 端口被占用

修改 `data/config.json` 中：

```json
{
  "system": {
    "web_bind": "0.0.0.0",
    "web_port": 8087
  }
}
```

该片段仅用于说明字段；不要用它覆盖完整配置文件。

### 工具链兼容

项目将 SQLx 固定为 `0.8.6`，因为 SQLx `0.9.0` 要求 Rust 1.94，而项目记录的工具链是 Rust 1.93.1。不要在未同步升级 Rust 和验证迁移的情况下单独提升 SQLx。

## 贡献与发布

- 开发约定和提交前检查见 [CONTRIBUTING.md](CONTRIBUTING.md)。
- 安全问题和脱敏要求见 [SECURITY.md](SECURITY.md)。
- 版本变化见 [CHANGELOG.md](CHANGELOG.md)。
- 本地打标签、构建发布物和敏感信息复核见 [发布清单](docs/RELEASE_CHECKLIST.md)。
- GitHub Actions 会执行前端构建、Rustfmt、全工作区测试、Clippy 和 release 构建；Dependabot 每月检查 Cargo、npm 和 Actions 依赖。

发布前应再次检查整个 Git 历史，而不只是当前工作区。如果真实凭据曾进入历史，必须先在对应站点或下载器中撤销并轮换，再重写历史。维护者负责执行远端 push、标签和镜像发布操作。

## 许可证

[PolyForm Noncommercial License 1.0.0](LICENSE)。非商业用途可以使用、研究、修改和分发；商业用途需要另行取得授权。
