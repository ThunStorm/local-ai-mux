import { useState } from "react";
import SoftwareIcon from "./SoftwareIcon";
import QuotaLines from "./QuotaLines";

export type Detection = { app_id: string; name: string; version: string | null; executable: string | null; install_path: string; detection_source: string; connectability: string; diagnostics: string[] };
export type QuotaBucket = { connection_id: string; bucket_id: string; label: string; remaining: number | null; limit: number | null; unit: string | null; reset_at: number | null; source: string; observed_at: number };
export type AuthStatus = "CHECKING" | "LOGIN_PENDING" | "READY" | "AUTH_REQUIRED" | "ERROR";
export type ModelTestStatus = "VERIFYING" | "VERIFIED" | "FAILED";
export type VerificationTarget = { id: string; executable: string };
export type ConnectionVerification = { executable: string } & (
  { status: "QUEUED" | "VERIFYING" | "VERIFIED" } | { status: "FAILED"; detail: string }
);
export type VerificationBatch = { total: number; completed: number; passed: number; skipped: number };
type Filter = "all" | "saved" | "connectable" | "detected";
type Props = {
  runtimeStatuses?: Record<string, { state: string; observed_at: number; source: string }>;
  applications: Detection[];
  connected: [string, string][];
  added: [string, string][];
  selectedModels: Record<string, string[]>;
  authStatuses: Record<string, AuthStatus>;
  connectionVerifications: Record<string, ConnectionVerification>;
  modelTests: Record<string, ModelTestStatus>;
  quotaBuckets: QuotaBucket[];
  busy: boolean;
  scanning: boolean;
  scanned: boolean;
  scanFailed: boolean;
  authMessage: string;
  batch: VerificationBatch | null;
  refreshFailed: boolean;
  adding: string | null;
  locale: "zh" | "en";
  onVerify: (targets: VerificationTarget[], skipped?: number) => Promise<boolean>;
  onRescan: () => void;
  onCheckAuth: (id: string, executable: string) => void;
  onCliLogin: (id: string, executable: string) => void;
  onVerifyModel: (model: string) => void;
  onHide: (id: string) => void;
  onDisconnect: (id: string) => void;
  onToggleAdded: (id: string, path: string) => void;
};

const connectable = (app: Detection) => app.connectability === "SUPPORTED_VERSION_UNKNOWN" && !!app.executable;
const addable = (app: Detection) => app.detection_source !== "executable" && app.detection_source !== "windows_app_paths" && app.connectability !== "BROKEN_INSTALL";

export default function ApplicationInventory({ runtimeStatuses = {}, applications, connected, added, selectedModels, authStatuses, connectionVerifications, modelTests, quotaBuckets, busy, scanning, scanned, scanFailed, authMessage, batch, refreshFailed, adding, locale, onVerify, onRescan, onCheckAuth, onCliLogin, onVerifyModel, onHide, onDisconnect, onToggleAdded }: Props) {
  const zh = locale === "zh";
  const [preferred, setPreferred] = useState<Record<string, string>>({});
  const [modelToTest, setModelToTest] = useState<Record<string, string>>({});
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<Filter>("all");
  const groups = new Map<string, Detection[]>();
  for (const item of applications) groups.set(item.app_id, [...(groups.get(item.app_id) ?? []), item]);
  const saved = (id: string) => connected.find(([name, path]) => name === (id === "mimo" ? "mimocode" : id) && !path.includes("credential:"))?.[1];
  const rows = [...groups].map(([id, entries]) => {
    const desktop = entries.find(addable);
    const bridges = entries.filter(connectable);
    const bundled = desktop && bridges.find(item => item.install_path === desktop.install_path);
    const connectedPath = saved(id);
    const choice = bridges.find(item => item.executable === (connectedPath ?? preferred[id])) ?? bundled ?? bridges[0];
    const executable = (id === "mimo" && connectedPath) || choice?.executable;
    const auth = executable ? authStatuses[executable] : undefined;
    const target = executable && auth !== "AUTH_REQUIRED" && auth !== "CHECKING" && auth !== "LOGIN_PENDING" ? { id, executable } : null;
    const category: Filter = connectedPath ? "saved" : bridges.length ? "connectable" : "detected";
    return { id, entries, desktop, bridges, connectedPath, choice, executable, auth, target, category };
  });
  const targets = rows.flatMap(row => row.target ? [row.target] : []);
  const checkingAuth = rows.some(row => row.auth === "CHECKING");
  const visible = rows.filter(row => (filter === "all" || row.category === filter) && row.entries.some(item => `${item.name} ${item.install_path} ${item.executable ?? ""}`.toLocaleLowerCase().includes(query.toLocaleLowerCase())));
  const filters: { id: Filter; label: string }[] = [
    { id: "all", label: zh ? "全部" : "All" },
    { id: "saved", label: zh ? "已保存" : "Saved" },
    { id: "connectable", label: zh ? "可添加" : "Connectable" },
    { id: "detected", label: zh ? "仅检测" : "Detected" },
  ];

  const found = scanned ? rows.length : "…";
  let headingStatus = zh ? `发现 ${found} 个应用 · 已保存 ${connected.length} 个连接` : `${found} apps found · ${connected.length} saved connections`;
  if (batch) {
    const failed = batch.completed - batch.passed;
    headingStatus = zh ? `已完成 ${batch.completed}/${batch.total} · 通过 ${batch.passed} · 失败 ${failed} · 跳过 ${batch.skipped}`
      : `Checked ${batch.completed}/${batch.total} · ${batch.passed} passed · ${failed} failed · ${batch.skipped} skipped`;
  }
  if (refreshFailed) headingStatus += zh ? " · 运行状态、路由或额度刷新失败" : " · Runtime, routing or quota refresh failed";

  return <section className="inventory">
    <header className="page-heading inventory-heading">
      <div><h1>{zh ? "应用与连接" : "Apps & connections"}</h1><p role="status" title={headingStatus}>{headingStatus}</p></div>
      <div className="inventory-heading-actions">
        <button className="primary" disabled={busy || scanning || checkingAuth || !targets.length} onClick={() => onVerify(targets, rows.length - targets.length)}>{zh ? "一键验证" : "Verify all"}</button>
        <button disabled={scanning || busy} onClick={onRescan}>{scanning ? zh ? "扫描中…" : "Scanning…" : zh ? "重新扫描" : "Rescan"}</button>
      </div>
    </header>
    {!scanned && !scanFailed && <p role="status">{zh ? "扫描中…" : "Scanning…"}</p>}
    {scanned && <>
    {authMessage && <p className="notice" role="status">{authMessage}</p>}
    <div className="inventory-tools"><input type="search" aria-label={zh ? "搜索应用或安装路径" : "Search app or path"} placeholder={zh ? "搜索应用或安装路径" : "Search app or installation path"} value={query} onChange={event => setQuery(event.target.value)} /><div className="segmented" aria-label={zh ? "应用状态筛选" : "App status filter"}>{filters.map(item => <button key={item.id} type="button" className={filter === item.id ? "active" : ""} aria-pressed={filter === item.id} onClick={() => setFilter(item.id)}>{item.label}<span>{item.id === "all" ? rows.length : rows.filter(row => row.category === item.id).length}</span></button>)}</div></div>
    <div className="inventory-list" role="list">{visible.length === 0 && <p className="empty-state">{zh ? "没有符合条件的应用。" : "No apps match this view."}</p>}{visible.map(({ id, entries, desktop, bridges, connectedPath, choice, executable, auth, target }) => {
      const lastVerification = connectionVerifications[id];
      const verification = lastVerification?.executable === executable ? lastVerification : undefined;
      const verificationLabel = verification?.status === "VERIFIED" ? zh ? "验证通过" : "Connection verified"
        : verification?.status === "FAILED" ? zh ? "验证失败" : "Verification failed"
        : verification?.status === "QUEUED" ? zh ? "等待验证" : "Queued" : zh ? "验证中…" : "Verifying…";
      const verify = async () => {
        if (target && await onVerify([target]) && !connectedPath) {
          setFilter(current => current === "connectable" ? "saved" : current);
        }
      };
      const isAdded = desktop && added.some(([name, path]) => name === id && path === desktop.install_path);
      const display = desktop ?? choice ?? entries[0];
      const modelCount = selectedModels[id]?.length;
      const selectedModel = selectedModels[id]?.includes(modelToTest[id]) ? modelToTest[id] : selectedModels[id]?.[0];
      const authLabel = auth === "READY" ? zh ? "已登录" : "Signed in" : auth === "AUTH_REQUIRED" ? zh ? "需要登录" : "Sign-in required" : auth === "CHECKING" || auth === "LOGIN_PENDING" ? zh ? "登录状态确认中" : "Checking sign-in" : auth === "ERROR" ? zh ? "登录状态无法确认" : "Sign-in status unavailable" : null;
      const authApplies = id === "codex" || id === "qoder" || id === "qoder-cn" || auth === "AUTH_REQUIRED";
      const buckets = id === "mimo" ? [] : quotaBuckets.filter(item => item.connection_id === id);
      const runtime = runtimeStatuses[id === "mimo" ? "mimocode" : id];
      const currentRuntime = runtime && Date.now() / 1000 - runtime.observed_at <= 30 && runtime.observed_at <= Date.now() / 1000;
      const runtimeLabel = runtime && (zh ? ({ ACTIVE: "正在执行", IDLE: "空闲", BUSY: "连接忙碌", COOLDOWN: "冷却中", UNAVAILABLE: "不可用" }[runtime.state] ?? "未知") : runtime.state);
      const status = connectedPath && currentRuntime ? runtimeLabel : connectedPath ? id === "mimo" ? zh ? "MiMo Code 本次运行已连接 · 令牌30分钟" : "MiMo Code connected · 30-minute token" : zh ? "已保存连接，运行状态待检" : "Saved connection; runtime unchecked" : choice ? zh ? "官方运行时待验证" : "Runtime not yet verified" : isAdded ? zh ? "已登记应用，暂无 API 桥" : "App recorded; no API bridge" : desktop ? zh ? "仅检测到，暂无 API 桥" : "Detected; no API bridge" : zh ? "暂不支持 API 接入" : "API connection unsupported";
      const badge = <span className="connection-badge" data-status={verification?.status}>
        <span aria-hidden="true">{verification?.status === "VERIFIED" ? "✓" : verification?.status === "FAILED" ? "!" : "…"}</span><span>{verificationLabel}</span>
      </span>;
      return <article className="inventory-row" role="listitem" key={id}>
        <div className="inventory-main"><SoftwareIcon id={id} name={display.name} /><div className="inventory-identity">
          <h2>{display.name}</h2><p>{display.version ? `${zh ? "版本" : "Version"} ${display.version}` : zh ? "版本未知" : "Version unknown"}{connectedPath && modelCount !== undefined && ` · ${modelCount} ${zh ? "个已报告模型" : "reported models"}`}</p><small title={display.install_path}>{display.install_path}</small>
          {executable && <div className="connection-result" role="status">{verification && (verification.status === "FAILED"
            ? <details className="connection-failure"><summary title={verification.detail}>{badge}</summary><p>{verification.detail}</p></details> : badge)}</div>}
        </div></div>
        <div className="inventory-state">
          <span className={`state-label ${connectedPath ? "saved" : ""}`}><span className="status-dot" />{status}</span>
          {choice && authApplies && <small className="auth-state">{authLabel ?? (zh ? "登录状态待检查" : "Sign-in unchecked")}</small>}
          {connectedPath && runtime && <small title={zh ? "来源：本机占用与 Adapter 健康，不代表真实推理验收" : "Source: local activity and adapter health; not a live model test"}>{zh ? "状态观测" : "Observed"} {new Date(runtime.observed_at * 1000).toLocaleTimeString()}{!currentRuntime && (zh ? " · 已过期" : " · Stale")}</small>}
          {connectedPath && <QuotaLines buckets={buckets} locale={locale} />}
        </div>
        <div className="inventory-action">
          {executable && auth === "AUTH_REQUIRED" && (id === "codebuddy" ? <a href="https://www.codebuddy.cn/docs/cli/quickstart" target="_blank" rel="noreferrer">{zh ? "登录说明" : "Sign-in guide"}</a> : <button disabled={busy} onClick={() => onCliLogin(id, executable)}>{zh ? `登录 ${id === "mimo" ? "MiMo Code" : display.name}` : `Sign in to ${id === "mimo" ? "MiMo Code" : display.name}`}</button>)}
          {executable && (id === "codex" || id === "qoder" || id === "qoder-cn") && (!auth || auth === "ERROR") && <button disabled={busy} onClick={() => onCheckAuth(id, executable)}>{zh ? "检查登录" : "Check sign-in"}</button>}
          {(connectedPath || executable) && auth !== "AUTH_REQUIRED" && <button className={connectedPath ? undefined : "primary"} disabled={busy || scanning || !target} onClick={verify}>{zh ? "验证连接" : "Verify connection"}</button>}
          {connectedPath && <button disabled={busy} onClick={() => onDisconnect(id === "mimo" ? "mimocode" : id)}>{zh ? "断开" : "Disconnect"}</button>}
          {!connectedPath && !choice && (desktop
            ? <button disabled={adding !== null} onClick={() => onToggleAdded(id, desktop.install_path)}>{adding === desktop.install_path ? zh ? "处理中…" : "Working…" : isAdded ? zh ? "移除登记" : "Remove record" : zh ? "登记应用" : "Record app"}</button>
            : <span className="unavailable-action">{zh ? "暂不支持" : "Unsupported"}</span>)}

        </div>
        <details className="inventory-detail"><summary>{zh ? "安装与诊断" : "Installations and diagnostics"}</summary><div className="inventory-secondary-actions"><button className="quiet" disabled={busy} title={zh ? "仅从列表隐藏，可在下方恢复" : "Hide from list; restore below"} onClick={() => onHide(id)}>{zh ? "移出列表" : "Hide"}</button></div>{bridges.length > 1 && !connectedPath && <label>{zh ? "接入方式" : "Runtime"}<select disabled={busy || scanning} value={choice?.executable ?? ""} onChange={event => setPreferred(current => ({ ...current, [id]: event.target.value }))}>{bridges.map(item => <option key={item.executable} value={item.executable!}>{item.executable}</option>)}</select></label>}<ul>{entries.map(item => <li key={`${item.detection_source}:${item.install_path}:${item.executable ?? ""}`}><code>{item.executable ?? item.install_path}</code>{item.diagnostics.map(detail => <span key={detail}>{detail}</span>)}</li>)}</ul>{selectedModels[id]?.length > 0 && <><strong>{zh ? "已报告模型" : "Reported models"}</strong><ul>{selectedModels[id].map(model => <li key={model}><code>{model}</code></li>)}</ul><div className="model-test"><label>{zh ? "选择模型" : "Model"}<select value={selectedModel ?? ""} onChange={event => setModelToTest(current => ({ ...current, [id]: event.target.value }))}>{selectedModels[id].map(model => <option key={model} value={model}>{model}</option>)}</select></label><button disabled={busy || !selectedModel || modelTests[selectedModel ?? ""] === "VERIFYING"} onClick={() => selectedModel && onVerifyModel(selectedModel)}>{modelTests[selectedModel ?? ""] === "VERIFYING" ? zh ? "测试中…" : "Testing…" : zh ? "测试此模型（可能消耗额度）" : "Test model (may use quota)"}</button>{modelTests[selectedModel ?? ""] === "VERIFIED" && <span role="status">{zh ? "真实短请求已通过" : "Real short request passed"}</span>}{modelTests[selectedModel ?? ""] === "FAILED" && <span role="status">{zh ? "测试失败，查看页面错误" : "Test failed; see page error"}</span>}</div></>}{buckets.length > 0 && <p>{buckets.map(bucket => `${bucket.label} · ${zh ? "上次观测" : "Observed"} ${new Date(bucket.observed_at * 1000).toLocaleString(zh ? "zh-CN" : "en-US")}${bucket.reset_at ? ` · ${zh ? "重置" : "Resets"} ${new Date(bucket.reset_at * 1000).toLocaleString(zh ? "zh-CN" : "en-US")}` : ""}`).join(" / ")}</p>}</details>
      </article>;
    })}</div>
    </>}
  </section>;
}
