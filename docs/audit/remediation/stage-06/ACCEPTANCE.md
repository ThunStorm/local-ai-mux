# Stage 06 / WP10a 综合验收

本页保留首次验收。下游修复与实际本机部署结果见[授权续办](AUTHORIZED_FOLLOWUP.md)。

**门禁 BLOCKED。** LocalAiMux 离线候选综合检查通过。do-not-litter 在已经派发且本地持久化失败后重复发送生成请求，阻断下游验收及合并建议。

| 验证 | 结果 |
|---|---|
| macOS ARM64 `bash scripts/verify.sh` | Rust 175 通过、0 失败、3 忽略。前端 15 通过，类型检查、Vite 构建、格式和版本/链接检查通过。 |
| Rust 严格 Clippy | 全仓 all-targets 通过，单独开启 compat-harness 也通过。 |
| 官方 SDK，隔离端口 18330 | Python 3.24.0 与 TypeScript 7.23.0 各通过 25 个兼容用例，另各通过 1 个默认重试配置的 500 单次请求用例。 |
| 连接、权限、额度、会话、录制与生命周期 | 随全仓通过。覆盖旧实例结果、撤销和降权后的等待请求、同代续接、捕获隐私、终态事务、投递期限及目录并行。基准在 Stage 05 独立执行。 |
| 临时 HOME 部署恢复 | 13 个测试方法通过，包括代理失败、状态恢复和中断。命令替身完成全部系统操作。 |
| 桌面现有功能 | 从 App 处理函数进行模拟 IPC 回放，批量逐项继续与汇总、同路径 MiMo Code 验证、旧短测拒绝、失效提示均通过。前端还通过网关事件与轮询反序的 Node 回归。 |
| do-not-litter，隔离端口 18331 | 5 通过、1 失败。实际消费代码版本 `c0a944a15be29728671507613b1baf43d1ea2e97`，Python 3.12.14 ARM64，HTTPX 0.28.1。 |
| 文档和分支复核 | 缺陷台账保留 21 个原 ID。原 checkout 只含原审计资料的未跟踪目录，远程 main 仍为 `a13336bc`。运行中的 v0.3.1 进程和二进制指纹与 Stage 00 相同。 |

## 下游阻断细节

以 do-not-litter 的 `OpenAICompatibleProvider`、`FallbackLLMProvider` 及真实 HTTPX 传输消费模拟 Gateway。目录、合成提取、可信用量、请求关联、严格 JSON 拒绝、撤销、没有免费池、派发超时单次发送，以及长调用本地取消均有用例。

对合成 Adapter 已生成、终态 SQL 被拒绝的场景，两次 HTTP 响应都是 500，且均带 `x-should-retry: false` 与 `adapter_dispatched=true`。期望发送 1 次，实测 2 次，测试退出 1。do-not-litter 对未识别的 5xx 归为可重试，当前实现没有消费上述头。官方 SDK 在相同故障及默认重试配置下各发送 1 次。

下游修复需要独立授权。LocalAiMux 无法根据两份内容相同的请求判断第二次是新生成还是客户端重试，合并门禁持续阻断。下游复验应加上已派发或投递不明时的备用模型分支，确认业务总派发次数，保留确属派发前拒绝时的恢复策略。

## 独立执行方法

- 本仓语法与合成恢复测试为 `bash -n scripts/deploy-local-macos.sh` 和 `python3 tests/deployment/test_deploy_local_macos.py`。
- 设置 `LOCALMUX_DOWNSTREAM_SMOKE=1` 运行 `scripts/sdk-smoke.sh`，可启用默认重试的额外 SDK 用例。SDK Python 需安装锁定 requirements。
- 以下游 checkout 的 Python 3.12 环境运行 `tests/compatibility/do_not_litter_smoke.py`，令 `PYTHONPATH` 指向下游 `backend/src` 并启用 `PYTHONDONTWRITEBYTECODE=1`。先从 LocalAiMux 当前 Worktree 构建 `cargo build --locked -p localmux-gateway --features compat-harness --bin localmux-compat-server`。设置 `LOCALMUX_DOWNSTREAM_SMOKE=1`、合成 `LOCALMUX_TEST_API_KEY`、非 8317 的隔离 `LOCALMUX_TEST_PORT`，启动该二进制，客户端另设置相同端口的 `LOCALMUX_TEST_BASE_URL=http://127.0.0.1:<port>/v1`。测试后结束这个合成服务器进程。

## 未执行项

- 两个真实 CLI 目录测试保持忽略，需显式提供官方 CLI 路径。Release 基准默认忽略项已在 Stage 05 单独执行，前后共 18 次。
- 实机 macOS 安装、签名与下一次登录、真实 launchctl、菜单栏原生点击、辅助技术及 Windows 原生进程树/安装均 BLOCKED。模拟可证明脚本控制流和状态，原生端到端仍需审批及对应平台。
- 真实 Provider 模型、账户、额度消耗、厂商侧取消和计费，真实 SQLite、API Key 与登录态，实际 do-not-litter 视频任务、签名、公证、更新、合并和发布均未执行。SQLite 行级物理写量与完整 HTTP 长流性能另留证据。
