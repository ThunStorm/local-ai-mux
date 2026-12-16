# 稳定性治理执行状态

- 分支 `codex/stability-v0.3.2`，审计基线 `a13336bc0c3cfd79c518b9eb7bdf6fe16619d5f6`。
- Stage 00 / WP00 门禁通过，提交 `777172535ed1a80a4732c08ff64bf7d2885530de`，[验收](stage-00/ACCEPTANCE.md)。
- Stage 01 / WP04A 门禁通过，提交 `d4406ab48f7e71c64513e727c191426df1eaab5b`，[验收](stage-01/ACCEPTANCE.md)。
- Stage 02 / WP10 门禁通过，提交 `0960048b558c003dc12e16c8ef674b6b0d9d6de1`，[验收](stage-02/ACCEPTANCE.md)。真实安装和下次登录验证 BLOCKED，后续 Gateway 隔离测试无此依赖。
- Stage 03 门禁通过，[验收](stage-03/ACCEPTANCE.md)。当前阶段 Stage 04，先落实 WP07a 额度与 WP08a 会话代次，再验证生命周期、进程及状态。
- 恢复时先核对 `git log -1`、工作树状态和[缺陷台账](REMEDIATION_TRACKER.md)，从最近验收阶段续做。
- 阶段顺序为 00 基线 → 01 录制隐私 → 02 隔离部署恢复 → 03 连接与路由 → 04 生命周期及状态 → 05 录制性能 → 06 集成。
- 真实安装、登录代理、Provider、真实数据库和凭据、合并和发布需单独批准。阶段验证在合成环境进行。
