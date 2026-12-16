# 稳定性缺陷执行台账

以独立审计的 findings.json 为缺陷来源，严重度沿用最新版台账。关闭状态以本分支验收证据为准。

| 缺陷 | 等级 | 修复前观察 | 工作包 | 实施状态 |
|---|---|---|---|---|
| LOCAL-001 | P1 | 录制开关可追溯采集在途请求 | WP04A | 已关闭，入站固定许可及代次，输入和输出写入复核。见[验收](stage-01/ACCEPTANCE.md) |
| LOCAL-002 | P1 | Responses 接受未报告型号 | WP01 | 已关闭，Chat/Responses 精确目录一致。见[验收](stage-03/ACCEPTANCE.md) |
| LOCAL-003 | P1 | 撤销后已准入未派发请求继续执行 | WP01 | 已关闭，派发前读取当前 Key 权限。见[验收](stage-03/ACCEPTANCE.md) |
| LOCAL-004 | P1 | 别名先选全局赢家再判权限 | WP01 | 已关闭，候选权限先于排序。见[验收](stage-03/ACCEPTANCE.md) |
| LOCAL-005 | P1 | 非目标目录阻塞精确请求 | WP02b | 已关闭，精确选型只读目标及同代合并刷新。见[验收](stage-03/ACCEPTANCE.md) |
| LOCAL-006 | P1 | 断开重连仍可派发到旧实例 | 已关闭，旧结果、排队和原生会话均按连接代次隔离。见[验收](stage-04/ACCEPTANCE.md) |
| LOCAL-007 | P1 | 同 ID 重连沿用前一连接额度 | 已关闭，额度只信当前代次的可验证窗口。见[验收](stage-04/ACCEPTANCE.md) |
| LOCAL-008 | P1 | 消息内嵌未知字段静默忽略 | WP01 | 已关闭，嵌套消息严格解析并复验 SDK。见[验收](stage-03/ACCEPTANCE.md) |
| LOCAL-009 | P1 | 旧短测结果覆盖重连后的新型号状态 | 已关闭，旧短测与 IPC 结果拒收。见[验收](stage-04/ACCEPTANCE.md) |
| LOCAL-010 | P1 | 组长先退出后子进程可继续运行 | 部分关闭，ARM64 Unix 组长先退出回归通过，Windows 原生 BLOCKED。见[验收](stage-04/ACCEPTANCE.md) |
| LOCAL-011 | P1 | 生成成功与客户端投递不可区分 | 已关闭，独立终态与不可盲重试的错误。见[验收](stage-04/ACCEPTANCE.md) |
| LOCAL-012 | P2 | 长流录制累计写放大 | WP04B | 部分关闭，逻辑绑定量下降，物理写入未知，混合场景 CPU/RSS 上升。见[验收](stage-05/ACCEPTANCE.md) |
| LOCAL-013 | P2 | 托盘启停未同步主窗口状态 | 已关闭离线逻辑，原生托盘交互 BLOCKED。见[验收](stage-04/ACCEPTANCE.md) |
| LOCAL-014 | P2 | MiMo 开放平台连接文档指向已移除表单 | WP06 | 本轮范围外，后续规划 |
| LOCAL-015 | P0 | 默认 Key 跨存储崩溃恢复缺口 | WP05 | 本轮范围外，后续规划 |
| LOCAL-016 | P0 | 正式分发与更新证据未闭合 | WP10b | 本轮范围外，后续规划 |
| LOCAL-017 | P2 | 更新前空闲判断可能失效 | WP10b | 本轮范围外，后续规划 |
| LOCAL-018 | P0 | Unix 开发 Key 文件不满足正式发行安全存储门禁 | WP05 | 本轮范围外，后续规划 |
| LOCAL-019 | P2 | HTTP 发送错误丢失本地超时归因 | 已关闭，HTTP Adapter 期限归因。见[验收](stage-04/ACCEPTANCE.md) |
| LOCAL-020 | P2 | 周期 IPC 旧快照覆盖新的运行状态 | 已关闭，轮询按资源丢弃旧成功及旧错误。见[验收](stage-04/ACCEPTANCE.md) |
| LOCAL-021 | P2 | 已加载登录代理重新注册缺少失败补偿 | WP10 | 已关闭隔离缺陷，真实安装与下次登录 BLOCKED。见[验收](stage-02/ACCEPTANCE.md) |

Stage 06 额外阻断为 do-not-litter 对已派发后的终态持久化 500 重试。官方 SDK 在同一合成故障中只发一次 POST。原缺陷编号保持 21 项，详见[下游验收](stage-06/ACCEPTANCE.md)。
