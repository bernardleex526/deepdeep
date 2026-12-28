import { useEffect, useState } from "react";
import {
  AlertTriangle,
  Bell,
  Check,
  CheckCircle2,
  Copy,
  Database,
  Download,
  Eye,
  EyeOff,
  FolderArchive,
  Keyboard,
  Palette,
  Play,
  Plug,
  ShieldCheck,
  Sparkles,
  Upload,
  Volume2,
  VolumeX,
} from "lucide-react";
import {
  exportArchive,
  getArchiveSize,
  getSettings,
  importArchive,
  importSkinPack,
  installHooks,
  listSkins,
  setActiveSkin,
  setDemoMode,
  uninstallHooks,
  updateSettings,
} from "../api/tauri";
import { configureChime, playChime, type ChimeKind } from "../audio/chime";
import type {
  AppSettings,
  ArchiveOpResult,
  DemoScenario,
  HookInstallResult,
  HookTarget,
  LlmProvider,
  SettingsPatch,
  SkinManifest,
} from "../types/ipc";
import { MascotRenderer } from "../hud/mascot/MascotRenderer";
import { DEMO_SCENARIOS, formatBytes } from "./format";

interface HookCardMeta {
  target: HookTarget;
  name: string;
  configPath: string;
  description: string;
}

const HOOK_TARGETS: HookCardMeta[] = [
  {
    target: "claude_code",
    name: "Claude Code",
    configPath: "~/.claude/settings.json",
    description:
      "订阅 PreToolUse / PostToolUse / Notification / Stop / SubagentStop，毫秒级捕捉审批与完成。",
  },
  {
    target: "antigravity",
    name: "Antigravity",
    configPath: "~/.gemini/antigravity/hooks.json",
    description:
      "自动备份并合并 Antigravity Hooks 与 Transcript 双通道，实时追踪多步计划进度。",
  },
  {
    target: "codex",
    name: "Codex",
    configPath: "~/.codex/config.toml",
    description:
      "接入 Codex CLI / Desktop 通知钩子与 Rollout 日志，自动去重活跃与归档会话。",
  },
];

function SwitchToggle({
  id,
  label,
  description,
  checked,
  onChange,
}: {
  id: string;
  label: string;
  description?: string;
  checked: boolean;
  onChange: (next: boolean) => void;
}) {
  return (
    <div className="flex items-start justify-between gap-4 rounded-xl border border-abyss-800 bg-abyss-950/60 px-3.5 py-2.5">
      <label htmlFor={id} className="cursor-pointer space-y-0.5">
        <div className="text-xs font-medium text-slate-100">{label}</div>
        {description && (
          <div className="text-[11px] text-slate-400">{description}</div>
        )}
      </label>
      <button
        id={id}
        type="button"
        role="switch"
        aria-checked={checked}
        onClick={() => onChange(!checked)}
        className={`relative mt-0.5 inline-flex h-5 w-9 shrink-0 items-center rounded-full border transition ${
          checked
            ? "border-whale-coding/60 bg-whale-coding/30"
            : "border-abyss-700 bg-abyss-900"
        }`}
      >
        <span
          className={`inline-block h-3.5 w-3.5 rounded-full transition-transform ${
            checked
              ? "translate-x-4 bg-whale-coding"
              : "translate-x-0.5 bg-slate-400"
          }`}
        />
      </button>
    </div>
  );
}

export function SettingsView() {
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [skins, setSkins] = useState<SkinManifest[]>([]);
  const [dbSizeBytes, setDbSizeBytes] = useState<number>(0);
  const [loading, setLoading] = useState(true);
  const [saveNotice, setSaveNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  // Hooks section state
  const [hookResults, setHookResults] = useState<
    Partial<Record<HookTarget, HookInstallResult>>
  >({});
  const [hookBusy, setHookBusy] = useState<HookTarget | null>(null);
  const [copiedCurl, setCopiedCurl] = useState(false);

  // Skin import state
  const [skinImportPath, setSkinImportPath] = useState("");
  const [skinBusy, setSkinBusy] = useState(false);
  const [skinFeedback, setSkinFeedback] = useState<string | null>(null);

  // Local draft state for numeric/text inputs (committed on blur / Enter)
  const [httpPortDraft, setHttpPortDraft] = useState("");
  const [globalShortcutDraft, setGlobalShortcutDraft] = useState("");
  const [llmModelDraft, setLlmModelDraft] = useState("");
  const [llmEndpointDraft, setLlmEndpointDraft] = useState("");
  const [dbSoftLimitDraft, setDbSoftLimitDraft] = useState("");

  // LLM API key visibility & local draft input
  const [showApiKey, setShowApiKey] = useState(false);
  const [apiKeyDraft, setApiKeyDraft] = useState("");

  // Archive export/import state
  const [archivePath, setArchivePath] = useState("deepdeep-archive-backup.sqlite");
  const [archiveBusy, setArchiveBusy] = useState<"export" | "import" | null>(null);
  const [archiveResult, setArchiveResult] = useState<ArchiveOpResult | null>(null);

  // Chime test state
  const [chimeNotice, setChimeNotice] = useState<string | null>(null);

  const syncAllDrafts = (loaded: AppSettings) => {
    setHttpPortDraft(String(loaded.http_port));
    setGlobalShortcutDraft(loaded.hud.global_shortcut);
    setLlmModelDraft(loaded.llm_assist.model);
    setLlmEndpointDraft(loaded.llm_assist.endpoint);
    setDbSoftLimitDraft(String(loaded.privacy.db_soft_limit_mb));
    setApiKeyDraft(loaded.llm_assist.api_key ?? "");
  };

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError(null);

    void Promise.all([getSettings(), listSkins(), getArchiveSize()])
      .then(([loadedSettings, loadedSkins, archiveSize]) => {
        if (!active) return;
        setSettings(loadedSettings);
        setSkins(loadedSkins);
        setDbSizeBytes(archiveSize);
        syncAllDrafts(loadedSettings);
        configureChime({
          muted: loadedSettings.notifications.muted,
          volume: loadedSettings.notifications.volume,
        });
        setLoading(false);
      })
      .catch((err) => {
        if (!active) return;
        setError(err instanceof Error ? err.message : "加载设置失败");
        setLoading(false);
      });

    return () => {
      active = false;
    };
  }, []);

  useEffect(() => {
    if (!saveNotice) return;
    const timer = setTimeout(() => setSaveNotice(null), 3500);
    return () => clearTimeout(timer);
  }, [saveNotice]);

  const flashNotice = (msg: string) => {
    setSaveNotice(msg);
  };

  const applyPatch = async (patch: SettingsPatch, notice = "设置已自动保存") => {
    setError(null);
    try {
      const updated = await updateSettings(patch);
      setSettings(updated);
      if (patch.http_port !== undefined) {
        setHttpPortDraft(String(updated.http_port));
      }
      if (patch.hud?.global_shortcut !== undefined) {
        setGlobalShortcutDraft(updated.hud.global_shortcut);
      }
      if (patch.llm_assist?.model !== undefined) {
        setLlmModelDraft(updated.llm_assist.model);
      }
      if (patch.llm_assist?.endpoint !== undefined) {
        setLlmEndpointDraft(updated.llm_assist.endpoint);
      }
      if (patch.llm_assist?.api_key !== undefined) {
        setApiKeyDraft(updated.llm_assist.api_key ?? "");
      }
      if (patch.privacy?.db_soft_limit_mb !== undefined) {
        setDbSoftLimitDraft(String(updated.privacy.db_soft_limit_mb));
      }
      if (patch.notifications) {
        configureChime({
          muted: updated.notifications.muted,
          volume: updated.notifications.volume,
        });
      }
      flashNotice(notice);
    } catch (err) {
      setError(err instanceof Error ? err.message : "保存设置失败");
    }
  };

  const commitHttpPort = () => {
    if (!settings) return;
    const trimmed = httpPortDraft.trim();
    const port = Number(trimmed);
    if (!trimmed || !Number.isInteger(port) || port < 1024 || port > 65535) {
      setHttpPortDraft(String(settings.http_port));
      setError("HTTP 端口必须为 1024–65535 之间的整数");
      return;
    }
    if (port === settings.http_port) return;
    void applyPatch({ http_port: port }, `HTTP 端口已更新为 ${port}`);
  };

  const commitGlobalShortcut = () => {
    if (!settings) return;
    const trimmed = globalShortcutDraft.trim();
    if (!trimmed) {
      setGlobalShortcutDraft(settings.hud.global_shortcut);
      return;
    }
    if (trimmed === settings.hud.global_shortcut) return;
    void applyPatch(
      { hud: { global_shortcut: trimmed } },
      `全局快捷键已更新为 ${trimmed}`,
    );
  };

  const commitLlmModel = () => {
    if (!settings) return;
    const trimmed = llmModelDraft.trim();
    if (trimmed === settings.llm_assist.model) return;
    void applyPatch({ llm_assist: { model: trimmed } });
  };

  const commitLlmEndpoint = () => {
    if (!settings) return;
    const trimmed = llmEndpointDraft.trim();
    if (trimmed === settings.llm_assist.endpoint) return;
    void applyPatch({ llm_assist: { endpoint: trimmed } });
  };

  const commitApiKey = () => {
    if (!settings) return;
    const trimmed = apiKeyDraft.trim();
    const prev = settings.llm_assist.api_key ?? "";
    if (trimmed === prev) return;
    void applyPatch({
      llm_assist: {
        api_key: trimmed || null,
        api_key_configured: trimmed.length > 0,
      },
    });
  };

  const commitDbSoftLimit = () => {
    if (!settings) return;
    const trimmed = dbSoftLimitDraft.trim();
    const mb = Number(trimmed);
    if (!trimmed || !Number.isInteger(mb) || mb < 50 || mb > 5000) {
      setDbSoftLimitDraft(String(settings.privacy.db_soft_limit_mb));
      setError("数据库容量软上限必须为 50–5000 MB 之间的整数");
      return;
    }
    if (mb === settings.privacy.db_soft_limit_mb) return;
    void applyPatch(
      { privacy: { db_soft_limit_mb: mb } },
      `容量软上限已更新为 ${mb} MB`,
    );
  };

  const handleInstallHook = async (target: HookTarget) => {
    setHookBusy(target);
    setError(null);
    try {
      const res = await installHooks(target);
      setHookResults((prev) => ({ ...prev, [target]: res }));
      flashNotice(res.message);
    } catch (err) {
      setError(err instanceof Error ? err.message : `安装 ${target} Hooks 失败`);
    } finally {
      setHookBusy(null);
    }
  };

  const handleUninstallHook = async (target: HookTarget) => {
    setHookBusy(target);
    setError(null);
    try {
      const res = await uninstallHooks(target);
      setHookResults((prev) => ({ ...prev, [target]: res }));
      flashNotice(res.message);
    } catch (err) {
      setError(err instanceof Error ? err.message : `卸载 ${target} Hooks 失败`);
    } finally {
      setHookBusy(null);
    }
  };

  const handleSwitchSkin = async (skinId: string) => {
    setSkinBusy(true);
    setError(null);
    try {
      const manifest = await setActiveSkin(skinId);
      setSettings((prev) =>
        prev
          ? {
              ...prev,
              hud: { ...prev.hud, active_skin_id: manifest.id },
            }
          : prev,
      );
      setSkinFeedback(`已切换为皮肤「${manifest.name}」`);
      flashNotice(`已切换皮肤：${manifest.name}`);
    } catch (err) {
      setError(err instanceof Error ? err.message : "切换皮肤失败");
    } finally {
      setSkinBusy(false);
    }
  };

  const handleImportSkin = async () => {
    const trimmed = skinImportPath.trim();
    if (!trimmed) {
      setError("请输入有效的本地 .ddskin 或 .zip 皮肤包路径");
      return;
    }
    setSkinBusy(true);
    setError(null);
    try {
      const imported = await importSkinPack(trimmed);
      const updatedSkins = await listSkins();
      setSkins(updatedSkins);
      setSkinImportPath("");
      setSkinFeedback(`已导入皮肤包「${imported.name}」(${imported.id})`);
      flashNotice(`皮肤包导入成功：${imported.name}`);
    } catch (err) {
      setError(err instanceof Error ? err.message : "导入皮肤包失败");
    } finally {
      setSkinBusy(false);
    }
  };

  const handleTestChime = (kind: ChimeKind = "done") => {
    const volume = settings?.notifications.volume ?? 0.6;
    const played = playChime(kind, { muted: false, volume });
    setChimeNotice(
      played
        ? `已播放「${kind}」水泡提示音（音量 ${Math.round(volume * 100)}%）`
        : "当前环境无 Web Audio 输出，提示音调用已安全跳过",
    );
  };

  const handleExportArchive = async () => {
    const trimmed = archivePath.trim();
    if (!trimmed) {
      setError("请输入有效的本地归档导出文件路径");
      return;
    }
    setArchiveBusy("export");
    setError(null);
    try {
      const res = await exportArchive(trimmed);
      setArchiveResult(res);
      flashNotice(res.message);
    } catch (err) {
      setError(err instanceof Error ? err.message : "导出归档失败");
    } finally {
      setArchiveBusy(null);
    }
  };

  const handleImportArchive = async () => {
    const trimmed = archivePath.trim();
    if (!trimmed) {
      setError("请输入有效的本地归档导入文件路径");
      return;
    }
    setArchiveBusy("import");
    setError(null);
    try {
      const res = await importArchive(trimmed);
      setDbSizeBytes(await getArchiveSize());
      setArchiveResult(res);
      flashNotice(res.message);
    } catch (err) {
      setError(err instanceof Error ? err.message : "导入归档失败");
    } finally {
      setArchiveBusy(null);
    }
  };

  const handleDemoToggle = async (enabled: boolean, scenario?: DemoScenario) => {
    setError(null);
    try {
      const nextScenario = scenario ?? settings?.demo_scenario ?? "orca_parallel";
      await setDemoMode(enabled, nextScenario);
      const refreshed = await getSettings();
      setSettings(refreshed);
      flashNotice(
        enabled
          ? `已切换模拟演示场景：${DEMO_SCENARIOS.find((s) => s.id === nextScenario)?.title ?? nextScenario}`
          : "已关闭内置模拟演示模式（切换为实时监听模式）",
      );
    } catch (err) {
      setError(err instanceof Error ? err.message : "切换演示模式失败");
    }
  };

  const handleCopyCurl = async () => {
    const port = settings?.http_port ?? 47821;
    const snippet = `curl -X POST http://127.0.0.1:${port}/v1/events -H "Authorization: Bearer $DEEPDEEP_TOKEN" -H "Content-Type: application/json" -d '{"schema_version":1,"source":"orca_script","host_app":"orca","agent":"claude_code","session_id":"demo-1","event_type":"tool_start","payload":{"tool_name":"Bash","command":"cargo test","title":"Running tests"}}'`;
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard) {
        await navigator.clipboard.writeText(snippet);
      }
      setCopiedCurl(true);
      setTimeout(() => setCopiedCurl(false), 1800);
    } catch {
      setCopiedCurl(false);
    }
  };

  if (error && !settings) return <p role="alert">{error}</p>;
  if (loading || !settings) {
    return (
      <div className="flex h-64 items-center justify-center rounded-2xl border border-abyss-700/80 bg-abyss-900/80 text-xs text-slate-400">
        正在加载本地配置…
      </div>
    );
  }

  const dbSizeMb = dbSizeBytes / (1024 * 1024);
  const softLimitMb = Math.max(50, settings.privacy.db_soft_limit_mb);
  const dbUsagePct = Math.min(100, (dbSizeMb / softLimitMb) * 100);
  const nearDbSoftLimit = dbSizeMb >= softLimitMb * 0.8;

  return (
    <div className="preferences space-y-6">
      <nav aria-label="设置分组">
        {[
          ["hooks", "Agent 集成"], ["skins", "鲸鱼娘皮肤"], ["notify", "通知与悬浮窗"],
          ["llm", "模型辅助"], ["archive", "本地归档"], ["demo", "演示场景"],
        ].map(([id, label]) => (
          <button key={id} onClick={() => document.getElementById(`settings-${id}-heading`)?.scrollIntoView()}>
            {label}
          </button>
        ))}
      </nav>
      {/* Instant Save Toast / Error Banner */}
      {(saveNotice || error) && (
        <div className="save-feedback space-y-2">
          {saveNotice && (
            <div
              role="status"
              className="flex items-center justify-between gap-2 rounded-xl border border-emerald-400/35 bg-emerald-500/10 px-4 py-2.5 text-xs text-emerald-200"
            >
              <span className="inline-flex items-center gap-2">
                <CheckCircle2 className="h-4 w-4 text-emerald-300" />
                {saveNotice}
              </span>
              <button
                type="button"
                onClick={() => setSaveNotice(null)}
                className="text-emerald-300/80 hover:text-emerald-100"
              >
                关闭
              </button>
            </div>
          )}
          {error && (
            <div
              role="alert"
              className="flex items-center gap-2 rounded-xl border border-rose-400/35 bg-rose-500/10 px-4 py-2.5 text-xs text-rose-200"
            >
              {error}
              <button onClick={() => setError(null)}>关闭</button>
            </div>
          )}
        </div>
      )}

      {/* Section 1: One-Click Hooks Integration & Local HTTP Ingest API */}
      <section
        aria-labelledby="settings-hooks-heading"
        className="rounded-2xl border border-abyss-700/80 bg-abyss-900/80 p-5 shadow-lg"
      >
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div>
            <h2
              id="settings-hooks-heading"
              className="flex items-center gap-2 text-sm font-semibold text-slate-100"
            >
              <Plug className="h-4 w-4 text-whale-exploring" />
              Agent 集成
            </h2>
            <p className="mt-0.5 text-xs text-slate-400">
              安装前自动备份配置。卸载时保留其他设置。
            </p>
          </div>
          <span className="rounded-full border border-cyan-400/30 bg-cyan-500/10 px-2.5 py-0.5 text-[11px] text-cyan-200">
            混合双通道采集
          </span>
        </div>

        <div className="mt-4 grid grid-cols-1 gap-4 md:grid-cols-3">
          {HOOK_TARGETS.map((item) => {
            const result = hookResults[item.target];
            const isBusy = hookBusy === item.target;

            return (
              <div
                key={item.target}
                data-testid={`hook-card-${item.target}`}
                className="flex flex-col justify-between rounded-xl border border-abyss-700/80 bg-abyss-950/70 p-4"
              >
                <div>
                  <div className="flex items-center justify-between gap-2">
                    <h3 className="text-sm font-semibold text-slate-100">
                      {item.name}
                    </h3>
                    {result && (
                      <span
                        className={`rounded-full border px-2 py-0.5 text-[10px] font-medium ${
                          result.installed
                            ? "border-emerald-400/35 bg-emerald-500/15 text-emerald-300"
                            : "border-slate-500/30 bg-slate-500/15 text-slate-300"
                        }`}
                      >
                        {result.installed ? "已安装" : "已卸载"}
                      </span>
                    )}
                  </div>
                  <code className="mt-1.5 block truncate rounded bg-abyss-900 px-2 py-1 font-mono text-[11px] text-sky-300/90">
                    {item.configPath}
                  </code>
                  <p className="mt-2 text-xs leading-relaxed text-slate-400">
                    {item.description}
                  </p>
                </div>

                <div className="mt-4 space-y-2.5">
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      disabled={isBusy}
                      data-testid={`install-hook-${item.target}`}
                      onClick={() => void handleInstallHook(item.target)}
                      className="flex-1 rounded-lg border border-sky-400/40 bg-sky-500/15 px-3 py-1.5 text-xs font-medium text-sky-200 transition hover:bg-sky-500/25 disabled:opacity-50"
                    >
                      {isBusy ? "处理中…" : `安装 ${item.name} Hooks`}
                    </button>
                    <button
                      type="button"
                      disabled={isBusy}
                      data-testid={`uninstall-hook-${item.target}`}
                      onClick={() => void handleUninstallHook(item.target)}
                      className="rounded-lg border border-abyss-700 bg-abyss-900 px-3 py-1.5 text-xs text-slate-300 transition hover:border-rose-400/40 hover:text-rose-200 disabled:opacity-50"
                    >
                      卸载
                    </button>
                  </div>

                  {result && (
                    <div
                      data-testid={`hook-feedback-${item.target}`}
                      className="rounded-lg border border-abyss-700/90 bg-abyss-900/90 p-2.5 text-[11px] text-slate-300"
                    >
                      <p className="text-emerald-200">{result.message}</p>
                      {result.backup_path && (
                        <p className="mt-1 font-mono text-[10px] text-slate-400">
                          备份路径：{result.backup_path}
                        </p>
                      )}
                    </div>
                  )}
                </div>
              </div>
            );
          })}
        </div>

        {/* Local HTTP Ingest API Info */}
        <div className="mt-4 rounded-xl border border-abyss-700/80 bg-abyss-950/70 p-4">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div>
              <h3 className="text-xs font-semibold text-sky-200">
                本地 HTTP Ingest API（Orca 与自定义脚本开放上报）
              </h3>
              <p className="mt-0.5 text-[11px] text-slate-400">
                仅监听本机回环 <code className="font-mono text-slate-200">127.0.0.1</code>
                （绝不暴露局域网），强制校验本地随机 Bearer Token。
              </p>
            </div>
            <div className="flex items-center gap-2">
              <label
                htmlFor="http-port-input"
                className="text-[11px] text-slate-400"
              >
                端口
              </label>
              <input
                id="http-port-input"
                type="number"
                min={1024}
                max={65535}
                value={httpPortDraft}
                onChange={(e) => setHttpPortDraft(e.target.value)}
                onBlur={commitHttpPort}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    e.currentTarget.blur();
                  }
                }}
                className="w-24 rounded-lg border border-abyss-700 bg-abyss-900 px-2.5 py-1 font-mono text-xs text-slate-100 outline-none focus:border-whale-coding"
              />
            </div>
          </div>

          <div className="mt-3 flex flex-wrap items-center justify-between gap-2 rounded-lg border border-abyss-800 bg-abyss-900 px-3 py-2">
            <code className="font-mono text-xs text-whale-exploring">
              POST http://127.0.0.1:{settings.http_port}/v1/events
            </code>
            <button
              type="button"
              onClick={() => void handleCopyCurl()}
              className="inline-flex items-center gap-1.5 rounded-md border border-abyss-700 bg-abyss-950 px-2.5 py-1 text-[11px] text-slate-300 transition hover:border-sky-400/40 hover:text-sky-200"
            >
              {copiedCurl ? (
                <>
                  <Check className="h-3 w-3 text-emerald-300" />
                  已复制 curl 示例
                </>
              ) : (
                <>
                  <Copy className="h-3 w-3" />
                  复制 curl 示例
                </>
              )}
            </button>
          </div>
        </div>
      </section>

      {/* Section 2: Skin Pack Manager */}
      <section
        aria-labelledby="settings-skins-heading"
        className="rounded-2xl border border-abyss-700/80 bg-abyss-900/80 p-5 shadow-lg"
      >
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div>
            <h2
              id="settings-skins-heading"
              className="flex items-center gap-2 text-sm font-semibold text-slate-100"
            >
              <Palette className="h-4 w-4 text-whale-planning" />
              鲸鱼娘皮肤
            </h2>
            <p className="mt-0.5 text-xs text-slate-400">
              切换角色、动作和互动台词。
            </p>
          </div>
          <span className="rounded-full border border-violet-400/30 bg-violet-500/10 px-2.5 py-0.5 font-mono text-[11px] text-violet-200">
            svg-rig · spritesheet · webp · gif · apng
          </span>
        </div>

        <div className="mt-4 grid grid-cols-1 gap-3 md:grid-cols-2">
          {skins.map((skin) => {
            const isActive = settings.hud.active_skin_id === skin.id;
            const sampleLine =
              skin.dialogues.coding?.[0] ??
              skin.dialogues.idle_sleep?.[0] ??
              "深潜待命中…zzZ";

            return (
              <div
                key={skin.id}
                data-testid={`skin-card-${skin.id}`}
                className={`flex flex-col justify-between rounded-xl border p-4 transition ${
                  isActive
                    ? "border-whale-coding/60 bg-abyss-800/80 ring-1 ring-whale-coding/30"
                    : "border-abyss-700/80 bg-abyss-950/65"
                }`}
              >
                <div>
                  <div className="flex items-center gap-3">
                    <MascotRenderer state="coding" manifest={skin} size={60} paused />
                    <h3 className="flex-1 text-sm font-semibold text-slate-100">
                      {skin.name}
                    </h3>
                    <span className="rounded-md border border-abyss-700 bg-abyss-900 px-2 py-0.5 font-mono text-[10px] text-sky-300">
                      {skin.renderer}
                    </span>
                  </div>
                  <p className="mt-1 text-[11px] text-slate-400">
                    作者：{skin.author} · v{skin.version} ·{" "}
                    {Object.keys(skin.states).length} 个动画状态
                  </p>
                  <p className="mt-2 rounded-lg border border-abyss-800 bg-abyss-900/70 px-2.5 py-1.5 text-xs italic text-sky-200/90">
                    “{sampleLine}”
                  </p>
                </div>

                <div className="mt-3 flex items-center justify-between">
                  <code className="font-mono text-[10px] text-slate-500">
                    {skin.id}
                  </code>
                  <button
                    type="button"
                    disabled={skinBusy || isActive}
                    data-testid={`select-skin-${skin.id}`}
                    onClick={() => void handleSwitchSkin(skin.id)}
                    className={`rounded-lg px-3 py-1.5 text-xs font-medium transition ${
                      isActive
                        ? "border border-emerald-400/35 bg-emerald-500/15 text-emerald-300"
                        : "border border-sky-400/35 bg-sky-500/15 text-sky-200 hover:bg-sky-500/25"
                    }`}
                  >
                    {isActive ? "当前使用中" : "切换此皮肤"}
                  </button>
                </div>
              </div>
            );
          })}
        </div>

        {/* Import .ddskin / ZIP */}
        <div className="mt-4 rounded-xl border border-abyss-700/80 bg-abyss-950/70 p-4">
          <div className="flex flex-wrap items-center gap-2.5">
            <input
              type="text"
              aria-label="皮肤包路径"
              value={skinImportPath}
              onChange={(e) => setSkinImportPath(e.target.value)}
              placeholder="输入本地 .ddskin / .zip 路径（例如 ~/Downloads/neon-whale.ddskin）"
              className="min-w-[240px] flex-1 rounded-lg border border-abyss-700 bg-abyss-900 px-3 py-2 font-mono text-xs text-slate-100 placeholder:text-slate-500 outline-none focus:border-whale-coding"
            />
            <button
              type="button"
              disabled={skinBusy}
              onClick={() => void handleImportSkin()}
              className="inline-flex items-center gap-1.5 rounded-lg border border-violet-400/40 bg-violet-500/15 px-3.5 py-2 text-xs font-medium text-violet-200 transition hover:bg-violet-500/25 disabled:opacity-50"
            >
              <Upload className="h-3.5 w-3.5" />
              导入 .ddskin / ZIP
            </button>
          </div>
          {skinFeedback && (
            <p className="mt-2 text-xs text-emerald-300">{skinFeedback}</p>
          )}
          <p className="mt-2 text-[11px] leading-relaxed text-slate-400">
            皮肤规范提示：包内需包含 <code className="font-mono text-slate-300">skin.json</code>{" "}
            （支持 <code className="font-mono text-sky-300">svg-rig</code> /{" "}
            <code className="font-mono text-sky-300">spritesheet</code> /{" "}
            <code className="font-mono text-sky-300">webp</code> /{" "}
            <code className="font-mono text-sky-300">gif</code> /{" "}
            <code className="font-mono text-sky-300">apng</code>），导入自动校验防目录穿越（Zip Slip）、禁用脚本资源且单包 ≤ 30MB。
          </p>
        </div>
      </section>

      {/* Section 3: Notifications, Audio & Hotkeys */}
      <section
        aria-labelledby="settings-notify-heading"
        className="rounded-2xl border border-abyss-700/80 bg-abyss-900/80 p-5 shadow-lg"
      >
        <h2
          id="settings-notify-heading"
          className="flex items-center gap-2 text-sm font-semibold text-slate-100"
        >
          <Bell className="h-4 w-4 text-whale-approval" />
          通知与悬浮窗
        </h2>
        <p className="mt-0.5 text-xs text-slate-400">
          选择提醒时机、音量和悬浮窗快捷键。
        </p>

        <div className="mt-4 grid grid-cols-1 gap-4 lg:grid-cols-2">
          {/* Per-event notification toggles */}
          <div className="space-y-2.5">
            <h3 className="text-xs font-semibold text-slate-300">
              关键节点触发开关
            </h3>
            <SwitchToggle
              id="toggle-notify-done"
              label="任务完成（TurnStop）"
              description="Agent 完成当前轮次时推送提醒并触发撒花音效"
              checked={settings.notifications.on_done}
              onChange={(v) =>
                void applyPatch({ notifications: { on_done: v } })
              }
            />
            <SwitchToggle
              id="toggle-notify-approval"
              label="等待审批（WaitingApproval）"
              description="需要人工确认权限或终端命令时优先抢占并敲窗提醒"
              checked={settings.notifications.on_waiting_approval}
              onChange={(v) =>
                void applyPatch({ notifications: { on_waiting_approval: v } })
              }
            />
            <SwitchToggle
              id="toggle-notify-stalled"
              label="疑似卡住（Stalled）"
              description="静默时间超过动态阈值时发出提醒"
              checked={settings.notifications.on_stalled}
              onChange={(v) =>
                void applyPatch({ notifications: { on_stalled: v } })
              }
            />
            <SwitchToggle
              id="toggle-notify-retrying"
              label="报错重试（Retrying）"
              description="连续工具报错进入第 2 轮及以上重试循环时提醒"
              checked={settings.notifications.on_retrying}
              onChange={(v) =>
                void applyPatch({ notifications: { on_retrying: v } })
              }
            />
            <SwitchToggle
              id="toggle-skip-focused"
              label="聚焦目标窗口时跳过弹窗"
              description="当前正在看对应终端/IDE 时不重复弹出系统通知"
              checked={settings.notifications.skip_when_focused}
              onChange={(v) =>
                void applyPatch({ notifications: { skip_when_focused: v } })
              }
            />
          </div>

          {/* Audio, DND, Hotkey, HUD Auto-Hide */}
          <div className="space-y-4">
            {/* Audio volume + test button */}
            <div className="rounded-xl border border-abyss-800 bg-abyss-950/60 p-3.5 space-y-3">
              <div className="flex items-center justify-between">
                <span className="inline-flex items-center gap-1.5 text-xs font-medium text-slate-100">
                  {settings.notifications.muted ? (
                    <VolumeX className="h-4 w-4 text-slate-400" />
                  ) : (
                    <Volume2 className="h-4 w-4 text-whale-coding" />
                  )}
                  水泡轻提示音
                </span>
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    onClick={() =>
                      void applyPatch({
                        notifications: { muted: !settings.notifications.muted },
                      })
                    }
                    className={`rounded-lg border px-2.5 py-1 text-[11px] font-medium transition ${
                      settings.notifications.muted
                        ? "border-rose-400/35 bg-rose-500/15 text-rose-200"
                        : "border-abyss-700 bg-abyss-900 text-slate-300"
                    }`}
                  >
                    {settings.notifications.muted ? "已静音" : "开启音效"}
                  </button>
                  <button
                    type="button"
                    onClick={() => handleTestChime("done")}
                    className="inline-flex items-center gap-1 rounded-lg border border-sky-400/35 bg-sky-500/15 px-2.5 py-1 text-[11px] font-medium text-sky-200 transition hover:bg-sky-500/25"
                  >
                    <Play className="h-3 w-3" />
                    试听提示音
                  </button>
                </div>
              </div>

              <div className="flex items-center gap-3">
                <label htmlFor="chime-volume" className="text-[11px] text-slate-400">
                  音量
                </label>
                <input
                  id="chime-volume"
                  type="range"
                  min={0}
                  max={1}
                  step={0.05}
                  value={settings.notifications.volume}
                  onChange={(e) => {
                    const vol = Number(e.target.value);
                    void applyPatch({ notifications: { volume: vol } });
                  }}
                  className="flex-1 accent-sky-400"
                />
                <span className="w-10 text-right font-mono text-xs text-slate-200">
                  {Math.round(settings.notifications.volume * 100)}%
                </span>
              </div>

              {chimeNotice && (
                <p className="text-[11px] text-sky-300/90">{chimeNotice}</p>
              )}
            </div>

            {/* DND & Quiet Hours */}
            <div className="rounded-xl border border-abyss-800 bg-abyss-950/60 p-3.5 space-y-3">
              <SwitchToggle
                id="toggle-dnd"
                label="免打扰模式（DND）"
                description="静默全部系统弹窗与提示音，仍可在悬浮条查看进度"
                checked={settings.notifications.dnd_enabled}
                onChange={(v) =>
                  void applyPatch({ notifications: { dnd_enabled: v } })
                }
              />

              <div className="flex flex-wrap items-center gap-2 text-xs text-slate-300">
                <span className="text-[11px] text-slate-400">定时免打扰时段：</span>
                <select
                  aria-label="免打扰开始小时"
                  value={settings.notifications.dnd_start_hour ?? ""}
                  onChange={(e) =>
                    void applyPatch({
                      notifications: {
                        dnd_start_hour:
                          e.target.value === "" ? null : Number(e.target.value),
                      },
                    })
                  }
                  className="rounded-lg border border-abyss-700 bg-abyss-900 px-2 py-1 font-mono text-xs text-slate-100"
                >
                  <option value="">关闭</option>
                  {Array.from({ length: 24 }, (_, h) => (
                    <option key={h} value={h}>
                      {String(h).padStart(2, "0")}:00
                    </option>
                  ))}
                </select>
                <span className="text-slate-500">至</span>
                <select
                  aria-label="免打扰结束小时"
                  value={settings.notifications.dnd_end_hour ?? ""}
                  onChange={(e) =>
                    void applyPatch({
                      notifications: {
                        dnd_end_hour:
                          e.target.value === "" ? null : Number(e.target.value),
                      },
                    })
                  }
                  className="rounded-lg border border-abyss-700 bg-abyss-900 px-2 py-1 font-mono text-xs text-slate-100"
                >
                  <option value="">关闭</option>
                  {Array.from({ length: 24 }, (_, h) => (
                    <option key={h} value={h}>
                      {String(h).padStart(2, "0")}:00
                    </option>
                  ))}
                </select>
              </div>
            </div>

            {/* Global Hotkey + HUD Auto-Hide & Edge Peek */}
            <div className="rounded-xl border border-abyss-800 bg-abyss-950/60 p-3.5 space-y-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <label
                  htmlFor="global-hotkey-input"
                  className="inline-flex items-center gap-1.5 text-xs font-medium text-slate-100"
                >
                  <Keyboard className="h-3.5 w-3.5 text-whale-coding" />
                  全局显隐快捷键
                </label>
                <input
                  id="global-hotkey-input"
                  type="text"
                  value={globalShortcutDraft}
                  onChange={(e) => setGlobalShortcutDraft(e.target.value)}
                  onBlur={commitGlobalShortcut}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      e.currentTarget.blur();
                    }
                  }}
                  placeholder="CommandOrControl+Shift+D"
                  className="w-56 rounded-lg border border-abyss-700 bg-abyss-900 px-2.5 py-1 font-mono text-xs text-sky-200 outline-none focus:border-whale-coding"
                />
              </div>
              <p className="text-[11px] text-slate-400">
                默认 <kbd className="rounded border border-abyss-700 bg-abyss-900 px-1.5 py-0.5 font-mono text-[10px] text-slate-200">Cmd/Ctrl + Shift + D</kbd> 一键呼出或收起悬浮 HUD。
              </p>

              <SwitchToggle
                id="toggle-hud-autohide"
                label={`空闲 ${settings.hud.auto_hide_delay_secs} 秒后隐藏悬浮窗`}
                description="关闭后悬浮窗将保持显示。"
                checked={!settings.hud.always_visible}
                onChange={(autoHide) =>
                  void applyPatch({ hud: { always_visible: !autoHide } })
                }
              />

              <SwitchToggle
                id="toggle-hud-reduced-motion"
                label="减少动态效果"
                description="保留角色状态变化，暂停循环动画。"
                checked={settings.hud.reduced_motion}
                onChange={reduced_motion => void applyPatch({ hud: { reduced_motion } })}
              />
              <SwitchToggle
                id="toggle-hud-edge-peek"
                label="贴边半隐藏（Edge Peek）"
                description="在悬浮窗显示收起按钮，点击后只保留鲸鱼娘。"
                checked={settings.hud.edge_peek_enabled}
                onChange={(v) =>
                  void applyPatch({ hud: { edge_peek_enabled: v } })
                }
              />
            </div>
          </div>
        </div>
      </section>

      {/* Section 4: Optional Lightweight LLM / Ollama Semantic Assist */}
      <section
        aria-labelledby="settings-llm-heading"
        className="rounded-2xl border border-abyss-700/80 bg-abyss-900/80 p-5 shadow-lg"
      >
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div>
            <h2
              id="settings-llm-heading"
              className="flex items-center gap-2 text-sm font-semibold text-slate-100"
            >
              <Sparkles className="h-4 w-4 text-whale-coding" />
              模型辅助
            </h2>
            <p className="mt-0.5 text-xs text-slate-400">
              可选用本地或远程模型估计任务难度、分析异常。
            </p>
          </div>
          <span className="rounded-full border border-abyss-700 bg-abyss-950 px-2.5 py-0.5 font-mono text-[11px] text-slate-300">
            硬超时 {(settings.llm_assist.timeout_ms / 1000).toFixed(0)}s · 冷却{" "}
            {settings.llm_assist.cooldown_secs}s · 并发 1
          </span>
        </div>

        {/* Mandatory Clear Privacy Notice Banner */}
        <div
          role="note"
          data-testid="llm-privacy-banner"
          className="mt-4 flex items-start gap-3 rounded-xl border border-emerald-400/35 bg-emerald-950/30 p-3.5 text-xs leading-relaxed text-emerald-100"
        >
          <ShieldCheck className="mt-0.5 h-4 w-4 shrink-0 text-emerald-300" />
          <p>
            默认 100% 离线零费用；推荐优先使用本地 Ollama；若启用外部云端 API
            仅在开局定级或卡死归因时发送裁剪摘要，绝不上传历史库。
          </p>
        </div>

        <div className="mt-4 space-y-4">
          <SwitchToggle
            id="toggle-llm-assist"
            label="启用轻量 LLM / Ollama 语义辅助（默认关闭）"
            description="关闭时 100% 纯本地分层统计与生存分析，零网络请求"
            checked={settings.llm_assist.enabled}
            onChange={(enabled) =>
              void applyPatch({
                llm_assist: {
                  enabled,
                  provider:
                    enabled && settings.llm_assist.provider === "none"
                      ? "ollama"
                      : settings.llm_assist.provider,
                },
              })
            }
          />

          <div
            className={`grid grid-cols-1 gap-4 rounded-xl border border-abyss-800 bg-abyss-950/60 p-4 md:grid-cols-2 ${
              settings.llm_assist.enabled ? "" : "opacity-65"
            }`}
          >
            <div className="space-y-1.5">
              <label
                htmlFor="llm-provider-select"
                className="block text-xs font-medium text-slate-300"
              >
                模型通道（Provider）
              </label>
              <select
                id="llm-provider-select"
                value={
                  settings.llm_assist.provider === "none"
                    ? "ollama"
                    : settings.llm_assist.provider
                }
                onChange={(e) => {
                  const provider = e.target.value as LlmProvider;
                  void applyPatch({
                    llm_assist: {
                      provider,
                      endpoint:
                        provider === "ollama"
                          ? "http://127.0.0.1:11434"
                          : settings.llm_assist.endpoint ||
                            "https://api.openai.com/v1",
                    },
                  });
                }}
                className="w-full rounded-lg border border-abyss-700 bg-abyss-900 px-3 py-2 text-xs text-slate-100 outline-none focus:border-whale-coding"
              >
                <option value="ollama">Ollama（本地离线优先）</option>
                <option value="open_ai_compatible">
                  OpenAI Compatible（自定义云端快模型）
                </option>
              </select>
            </div>

            <div className="space-y-1.5">
              <label
                htmlFor="llm-model-input"
                className="block text-xs font-medium text-slate-300"
              >
                模型名称（Model）
              </label>
              <input
                id="llm-model-input"
                type="text"
                value={llmModelDraft}
                onChange={(e) => setLlmModelDraft(e.target.value)}
                onBlur={commitLlmModel}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    e.currentTarget.blur();
                  }
                }}
                placeholder="qwen2.5:3b"
                className="w-full rounded-lg border border-abyss-700 bg-abyss-900 px-3 py-2 font-mono text-xs text-slate-100 outline-none focus:border-whale-coding"
              />
            </div>

            <div className="space-y-1.5">
              <label
                htmlFor="llm-endpoint-input"
                className="block text-xs font-medium text-slate-300"
              >
                接口地址（Endpoint URL）
              </label>
              <input
                id="llm-endpoint-input"
                type="url"
                value={llmEndpointDraft}
                onChange={(e) => setLlmEndpointDraft(e.target.value)}
                onBlur={commitLlmEndpoint}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    e.currentTarget.blur();
                  }
                }}
                placeholder="http://127.0.0.1:11434"
                className="w-full rounded-lg border border-abyss-700 bg-abyss-900 px-3 py-2 font-mono text-xs text-slate-100 outline-none focus:border-whale-coding"
              />
            </div>

            <div className="space-y-1.5">
              <label
                htmlFor="llm-apikey-input"
                className="block text-xs font-medium text-slate-300"
              >
                API Key（仅 OpenAI Compatible 需要，本地加密保存）
              </label>
              <div className="relative flex items-center">
                <input
                  id="llm-apikey-input"
                  type={showApiKey ? "text" : "password"}
                  value={apiKeyDraft}
                  onChange={(e) => setApiKeyDraft(e.target.value)}
                  onBlur={commitApiKey}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      e.currentTarget.blur();
                    }
                  }}
                  placeholder="sk-••••••••••••••••"
                  autoComplete="off"
                  className="w-full rounded-lg border border-abyss-700 bg-abyss-900 py-2 pr-9 pl-3 font-mono text-xs text-slate-100 outline-none focus:border-whale-coding"
                />
                <button
                  type="button"
                  aria-label={showApiKey ? "隐藏 API Key" : "显示 API Key"}
                  onClick={() => setShowApiKey((v) => !v)}
                  className="absolute right-2.5 text-slate-400 hover:text-slate-200"
                >
                  {showApiKey ? (
                    <EyeOff className="h-3.5 w-3.5" />
                  ) : (
                    <Eye className="h-3.5 w-3.5" />
                  )}
                </button>
              </div>
            </div>

            <div className="flex flex-wrap items-center justify-between gap-2 text-[11px] text-slate-400 md:col-span-2">
              <span>
                保护参数：超时{" "}
                <strong className="font-mono text-slate-200">
                  {settings.llm_assist.timeout_ms}ms
                </strong>{" "}
                · 每会话冷却{" "}
                <strong className="font-mono text-slate-200">
                  {settings.llm_assist.cooldown_secs}s
                </strong>{" "}
                · 失败自动无缝降级至纯本地引擎
              </span>
              {settings.llm_assist.provider === "open_ai_compatible" && (
                <label className="inline-flex cursor-pointer items-center gap-2 text-amber-200">
                  <input
                    type="checkbox"
                    checked={settings.llm_assist.consent_granted}
                    onChange={(e) =>
                      void applyPatch({
                        llm_assist: { consent_granted: e.target.checked },
                      })
                    }
                    className="rounded border-amber-400/50 bg-abyss-900 accent-amber-400"
                  />
                  我知情并同意仅向外部 API 发送脱敏短摘要
                </label>
              )}
            </div>
          </div>
        </div>
      </section>

      {/* Section 5: Pure Local Archive & Migration */}
      <section
        aria-labelledby="settings-archive-heading"
        className="rounded-2xl border border-abyss-700/80 bg-abyss-900/80 p-5 shadow-lg"
      >
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div>
            <h2
              id="settings-archive-heading"
              className="flex items-center gap-2 text-sm font-semibold text-slate-100"
            >
              <Database className="h-4 w-4 text-whale-verifying" />
              本地归档
            </h2>
            <p className="mt-0.5 text-xs text-slate-400">
              零遥测、零云端同步；换机可一键迁移已“养熟”的预测基线与完整任务轨迹
            </p>
          </div>
          <span className="rounded-full border border-emerald-400/30 bg-emerald-500/10 px-2.5 py-0.5 font-mono text-[11px] text-emerald-300">
            SQLite WAL · {formatBytes(dbSizeBytes)}
          </span>
        </div>

        <div className="mt-4 space-y-4">
          {/* Archive Size & Path Card */}
          <div className="rounded-xl border border-abyss-800 bg-abyss-950/65 p-4 space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
              <span className="font-medium text-slate-200">
                本地归档体积：{formatBytes(dbSizeBytes)} / 软上限 {softLimitMb} MB
              </span>
              <div className="flex items-center gap-2">
                <label
                  htmlFor="db-soft-limit-input"
                  className="text-[11px] text-slate-400"
                >
                  容量软上限 (MB)
                </label>
                <input
                  id="db-soft-limit-input"
                  type="number"
                  min={50}
                  max={5000}
                  step={50}
                  value={dbSoftLimitDraft}
                  onChange={(e) => setDbSoftLimitDraft(e.target.value)}
                  onBlur={commitDbSoftLimit}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      e.currentTarget.blur();
                    }
                  }}
                  className="w-24 rounded-lg border border-abyss-700 bg-abyss-900 px-2 py-1 font-mono text-xs text-slate-100"
                />
              </div>
            </div>

            <div className="h-2 w-full overflow-hidden rounded-full bg-abyss-800">
              <div
                className={`h-full rounded-full transition-all ${
                  nearDbSoftLimit ? "bg-whale-approval" : "bg-whale-verifying"
                }`}
                style={{ width: `${Math.max(3, dbUsagePct)}%` }}
              />
            </div>

            {nearDbSoftLimit ? (
              <div className="flex items-center gap-2 rounded-lg border border-amber-400/35 bg-amber-500/10 px-3 py-2 text-xs text-amber-200">
                <AlertTriangle className="h-4 w-4 shrink-0" />
                本地归档已接近或超出 {softLimitMb} MB 软提醒阈值，建议导出备份或清理旧事件明细。
              </div>
            ) : (
              <p className="text-[11px] text-slate-400">
                标准归档路径：macOS{" "}
                <code className="font-mono text-slate-300">
                  ~/Library/Application Support/dev.deepdeep.app/deepdeep.db
                </code>{" "}
                · Windows{" "}
                <code className="font-mono text-slate-300">
                  %APPDATA%\DeepDeep\deepdeep.db
                </code>{" "}
                · Linux{" "}
                <code className="font-mono text-slate-300">
                  ~/.local/share/deepdeep/deepdeep.db
                </code>
              </p>
            )}
          </div>

          <SwitchToggle
            id="toggle-redact-secrets"
            label="入库前自动脱敏常见秘钥（sk-... / ghp_... / Bearer ...）"
            description="落盘前将疑似 API Token 替换为 [REDACTED]，降低本地误存明文凭据风险"
            checked={settings.privacy.redact_secrets}
            onChange={(v) =>
              void applyPatch({ privacy: { redact_secrets: v } })
            }
          />

          {/* Export / Import Archive Controls */}
          <div className="rounded-xl border border-abyss-800 bg-abyss-950/65 p-4 space-y-3">
            <div className="flex flex-wrap items-center gap-2.5">
              <div className="relative min-w-[240px] flex-1">
                <FolderArchive className="pointer-events-none absolute top-1/2 left-3 h-3.5 w-3.5 -translate-y-1/2 text-slate-400" />
                <input
                  type="text"
                  aria-label="归档备份文件路径"
                  value={archivePath}
                  onChange={(e) => setArchivePath(e.target.value)}
                  className="w-full rounded-lg border border-abyss-700 bg-abyss-900 py-2 pr-3 pl-9 font-mono text-xs text-slate-100 outline-none focus:border-whale-coding"
                />
              </div>

              <button
                type="button"
                disabled={archiveBusy !== null}
                onClick={() => void handleExportArchive()}
                className="inline-flex items-center gap-1.5 rounded-lg border border-emerald-400/35 bg-emerald-500/15 px-3.5 py-2 text-xs font-medium text-emerald-200 transition hover:bg-emerald-500/25 disabled:opacity-50"
              >
                <Download className="h-3.5 w-3.5" />
                {archiveBusy === "export" ? "导出中…" : "导出本地归档"}
              </button>

              <button
                type="button"
                disabled={archiveBusy !== null}
                onClick={() => void handleImportArchive()}
                className="inline-flex items-center gap-1.5 rounded-lg border border-sky-400/35 bg-sky-500/15 px-3.5 py-2 text-xs font-medium text-sky-200 transition hover:bg-sky-500/25 disabled:opacity-50"
              >
                <Upload className="h-3.5 w-3.5" />
                {archiveBusy === "import" ? "导入中…" : "导入本地归档"}
              </button>
            </div>

            {archiveResult && (
              <div className="rounded-lg border border-abyss-700 bg-abyss-900 px-3 py-2 text-xs text-slate-200">
                <span>{archiveResult.message}</span>
                <span className="ml-2 font-mono text-[11px] text-slate-400">
                  ({archiveResult.path} · {formatBytes(archiveResult.bytes)})
                </span>
              </div>
            )}
          </div>
        </div>
      </section>

      {/* Section 6: Built-in Simulator / Demo Mode */}
      <section
        aria-labelledby="settings-demo-heading"
        className="rounded-2xl border border-abyss-700/80 bg-abyss-900/80 p-5 shadow-lg"
      >
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <h2
              id="settings-demo-heading"
              className="flex items-center gap-2 text-sm font-semibold text-slate-100"
            >
              <Play className="h-4 w-4 text-whale-exploring" />
              演示场景
            </h2>
            <p className="mt-0.5 text-xs text-slate-400">
              演示任务不会写入本地历史。
            </p>
          </div>

          <button
            type="button"
            onClick={() => void handleDemoToggle(!settings.demo_mode)}
            className={`rounded-xl border px-3.5 py-1.5 text-xs font-medium transition ${
              settings.demo_mode
                ? "border-whale-coding/50 bg-whale-coding/20 text-sky-200"
                : "border-abyss-700 bg-abyss-950 text-slate-300 hover:border-sky-400/40"
            }`}
          >
            {settings.demo_mode ? "演示模式：运行中（点击关闭）" : "开启演示模式"}
          </button>
        </div>

        <div className="mt-4 grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-5">
          {DEMO_SCENARIOS.map((sc) => {
            const isSelected =
              settings.demo_mode && settings.demo_scenario === sc.id;
            return (
              <button
                key={sc.id}
                type="button"
                data-testid={`demo-scenario-${sc.id}`}
                onClick={() => void handleDemoToggle(true, sc.id)}
                className={`flex flex-col justify-between rounded-xl border p-3 text-left transition ${
                  isSelected
                    ? "border-whale-coding/60 bg-abyss-800/90 ring-1 ring-whale-coding/30"
                    : "border-abyss-800 bg-abyss-950/65 hover:border-abyss-600 hover:bg-abyss-850/70"
                }`}
              >
                <div>
                  <div className="flex items-center justify-between gap-1">
                    <span className={`text-xs font-semibold ${sc.accentClass}`}>
                      {sc.title}
                    </span>
                    {isSelected && (
                      <span className="h-2 w-2 rounded-full bg-whale-coding" />
                    )}
                  </div>
                  <p className="mt-1.5 text-[11px] leading-relaxed text-slate-400">
                    {sc.description}
                  </p>
                </div>
                <span className="mt-2 font-mono text-[10px] text-slate-500">
                  {sc.id}
                </span>
              </button>
            );
          })}
        </div>
      </section>
    </div>
  );
}

export default SettingsView;
