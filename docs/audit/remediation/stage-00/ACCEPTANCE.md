# Stage 00 / WP00 基线验收

- 基线、本地 main、origin/main 和远程 `refs/heads/main` 均为 `a13336bc0c3cfd79c518b9eb7bdf6fe16619d5f6`。原 checkout 的 315 个跟踪文件无改动，唯一未跟踪目录为原审计资料。开发分支从该 SHA 新建并挂接独立 Worktree。
- 运行版取样为 macOS 26.6.2 (25G83) ARM64，安装版 v0.3.1，PID 37369 监听 127.0.0.1:8317。安装文件 SHA-256 为 `0c407fdaa16c0595ee73651fc4e905d64122cca47eb01111d6d48915249d97c6`，与构建记录一致，构建记录源为 `main@7b17eff modified`，无法绑定干净提交。仅查看进程、文件和监听。
- 验证环境为 Rust 1.98.1 `aarch64-apple-darwin`、Node 24.18.0 ARM64、pnpm 11.19.0、系统 Python 3.14.6 ARM64。官方 SDK 环境为隔离 CPython 3.12.14 ARM64，按仓库 requirements 安装 openai 3.24.0。
- 开工前保留同 SHA 的原生 ARM64 反例。固定在元数据插入后、正文写入前打开录制，旧断言失败，日志为原审计的 `review/sequence.log`。该失败是 Stage 01 的修复目标。
- 当前 Worktree 原生 Rust `cargo test --locked --workspace` 通过 161 项、失败 0、显式忽略 2 项。普通运行转绿仍可与已确认的录制竞态并存。发布与文档链接检查、Rust 格式、前端类型检查、12 项测试及构建均通过。离线 pnpm 缓存缺失 tarball，核对 lockfile 后将原 checkout 已有依赖复制到独立 Worktree，仅对本次命令跳过 pnpm 的目录校验。
- 未验证真实 Provider、原生交互、正式安装/重启、真实登录代理、正式数据库、Windows 实机及分发链路。两个忽略项需要已安装 CLI 的显式路径。
- 两套 SDK 在独立端口 18326 顺序复验，Python OpenAI 3.24.0 和 TS OpenAI 7.23.0 各通过 25 项。Stage 00 门禁通过，录制反例进入 Stage 01。
