# 稳定性治理测试证据

## Stage 00 / WP00

详见 [Stage 00 验收](stage-00/ACCEPTANCE.md)。日志保存在开发 Worktree 同级的 `evidence/`。下列源文件位于原 checkout 的 `docs/LocalAiMux_Independent_Audit_Kit_2026-12-16/`，原件由原 checkout 保留。

| 审计输入 | SHA-256 |
|---|---|
| 00_BASELINE.md | `dc95910444a7b309a828c1b55b419615d2100ef1cd23898c56de1817629d38f9` |
| 01_INDEPENDENT_AUDIT.md | `500f546ba9a9be964e3422403409ce72df7c2dada762f9871e8f3f7a29889dc0` |
| 02_CROSS_VALIDATION.md | `3b6d5806bbfb8014ce0864205b270b8489b0d07a15229b00483caf29c9514616` |
| 03_REVISED_IMPLEMENTATION_PLAN.md | `25d0dfae10497bfafed2b2d9474e229d3543f8184c9fc06f03c8fd6780461e1d` |
| 04_EXECUTIVE_SUMMARY.md | `9f117d5d1aadb12a97b28f0089d1f83540962b5063fc03dad38f910cb60389ab` |
| findings.json | `53b546c8a41f08b19861ad59ce18ec4a28ffff04d10525f0776a6a295a3c7499` |
| audit_coverage.md | `4ec82e0c8609d3aae330f8704930686b890b5f4d73b2618f5c4aeb4cff84742a` |
| test_evidence.md | `3b72dff05feb28588f5d6a8c794dcd2b0bf98abbeef61567e2faf6f67ca6e8bf` |

| 命令 | 结果 | 日志 |
|---|---|---|
| `cargo test --locked --workspace` | 退出 0，161 通过，2 项真实 CLI 目录测试忽略 | `stage00-cargo-test.log` |
| 发布检查、`cargo fmt --check`、`pnpm typecheck/test/build` | 退出 0，前端 12 通过 | `stage00-frontend.log` |
| `LOCALMUX_TEST_PORT=18326 bash scripts/sdk-smoke.sh` | 退出 0，Python 25 通过、TypeScript 25 通过 | `stage00-sdk.log` |
| 同 SHA ARM64 停顿录制反例 | 审计原日志显示 1 失败，确认 LOCAL-001 | 原审计 `review/sequence.log` |

## Stage 01 / WP04A

| 命令 | 结果 | 日志 |
|---|---|---|
| 两个正式录制边界用例，生产修补前 | 分别退出 101，断言均命中旧请求正文 | `stage01-before.log` |
| `cargo test --locked -p localmux-gateway -p localmux-storage -p localmux-core -p localmux-telemetry` | 退出 0，77 通过，1 项真实 CLI 目录测试忽略 | `stage01-rust.log` |
| `LOCALMUX_TEST_PORT=18327 bash scripts/sdk-smoke.sh` | 退出 0，两套 SDK 各 25 通过 | `stage01-sdk.log` |
| 发布/文档链接、`cargo fmt --check`、`git diff --check` | 退出 0 | [验收](stage-01/ACCEPTANCE.md) |

## Stage 02 / WP10

| 命令 | 结果 | 日志 |
|---|---|---|
| `bash -n scripts/deploy-local-macos.sh` | 退出 0 | 脚本语法 |
| `python3 tests/deployment/test_deploy_local_macos.py` | 退出 0，13 个方法通过 | `stage02-deploy.log` |
| `bash scripts/verify.sh` | 退出 0，Rust 162 通过、2 忽略，前端 12 通过，类型检查及构建通过 | `stage02-verify.log` |

## Stage 03 · WP02a → WP01 → WP02b

| 命令或专项 | 结果 | 日志 |
|---|---|---|
| WP02a 旧 health 与旧限流结果固定时序 | 2 通过 | `stage03-wp02a.log` |
| WP01 既有虚拟时钟测试同步到派发时点 | 7 通过 | `stage03-wp01-lane.log` |
| WP02b 慢目录反例及修复 | 修复前退出 101；修复后的完整连接回归通过 | `stage03-wp02b-before.log`、`stage03-rust.log` |
| Gateway、Router、API types、Storage、Security、Desktop 测试 | 退出 0，103 通过，1 个真实 CLI 忽略 | `stage03-rust.log` |
| 相关六 crate `cargo clippy --all-targets -- -D warnings` | 退出 0 | `stage03-clippy.log` |
| `LOCALMUX_TEST_PORT=18328 bash scripts/sdk-smoke.sh` | 退出 0，两套 SDK 各 25 通过 | `stage03-sdk.log` |

## Stage 04 · WP07a、WP08a、WP03a、WP03b、WP09

| 命令或专项 | 结果 | 日志 |
|---|---|---|
| 连接隔离回归 | 9 通过，额度和同代次续接两项新增 | `stage04-quota-session.log` |
| 调用记录及终态回归 | 16 通过，投递与持久化错误分别覆盖 | `stage04-execution.log` |
| Adapter SDK、Codex、Desktop、Quota 专项 | 通过，涵盖正常回收、无关进程及 HTTP 进入/读取两个超时 | `stage04-process.log` |
| Gateway、Adapter SDK、Desktop 严格 Clippy | 退出 0 | `stage04-clippy.log` |
| `LOCALMUX_TEST_PORT=18329 bash scripts/sdk-smoke.sh` | 两套 SDK 各 25 通过 | `stage04-sdk.log` |
| `bash scripts/verify.sh` | 退出 0，Rust 174 通过、2 忽略，前端 15 通过及类型/构建通过 | `stage04-verify.log` |

## Stage 05 / WP04B

| 命令或专项 | 结果 | 日志 |
|---|---|---|
| `cargo test --locked --release -p localmux-gateway --lib --no-run` 与 `file` | 前后 Release 构建通过，Mach-O ARM64 | `stage05-release-before-build.log`、`stage05-release-after-build.log` |
| ARM64 Release，三个场景各三轮，前后共 18 次 | 全部退出 0，每个有录制场景逐字核对脱敏结果 | `stage05-before.log`、`stage05-after.log`、[指标](stage-05/ACCEPTANCE.md) |
| Release 后缀与 Debug 调用记录、Gateway、Storage、Telemetry | Release 1 通过，Debug 45 通过、默认忽略基准 1 项 | `stage05-regression.log` |
| Storage 追加持久化后重开恢复测试 | 退出 0，14 通过 | `stage05-storage-recovery.log` |

## Stage 06 / WP10a

| 命令或专项 | 结果 | 日志 |
|---|---|---|
| `bash scripts/verify.sh` | 退出 0，Rust 175 通过、3 忽略，前端 15 通过，前端类型/构建和仓库检查通过 | `stage06-verify.log` |
| 工作区严格 Clippy，并开启 compat-harness 复验 | 两次退出 0 | `stage06-clippy.log` |
| `LOCALMUX_DOWNSTREAM_SMOKE=1 LOCALMUX_TEST_PORT=18330 bash scripts/sdk-smoke.sh` | Python 与 TS 各 25 通过，各加一项默认配置仅发一次的重试回归 | `stage06-sdk.log` |
| 部署语法和 13 项隔离脚本回归 | 退出 0 | `stage06-deploy.log` |
| App 处理函数模拟 IPC 回放 | 批量汇总、MiMo 同路径、过时短测、失效提示通过 | `stage06-inventory.log` |
| 下游当前客户端合成合同，端口 18331 | 退出 1，5 通过，持久化 500 重试用例失败；实际响应头两次均为 false | `stage06-downstream.log` |

## 授权续办

| 专项 | 结果 | 日志 |
|---|---|---|
| 新 do-not-litter 候选真实客户端消费隔离 Gateway | 6/6，已派发持久化失败只 POST 一次 | `authorized-downstream-contract.log` |
| 下游后端全量 | 1107 通过、4 跳过，Ruff 通过 | `authorized-downstream-pytest.log` |
| 本地打包、重部署及原登录代理 | 退出 0 | `authorized-package.log`、`authorized-deploy.log` |
| ARM64、签名、包指纹、原生启停与回环健康 | 通过，API 恢复原停止状态 | `authorized-post-install.log`、`authorized-loopback-health.json` |
| Schema 13、完整性、外键与业务表等价 | 通过，仅正常启动额度表刷新 | `authorized-db-final.log` |

备份、运行版本及原生待测项见[授权续办验收](stage-06/AUTHORIZED_FOLLOWUP.md)。

长流补测前后各六次均通过。日志 `authorized-recording-kernel-io.log`，同级 `recording-kernel-io.c` 和 `authorized-kernel-io-switch.patch` 为本次临时可复现夹具。
