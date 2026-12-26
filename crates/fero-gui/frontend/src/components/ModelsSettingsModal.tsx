import { useEffect, useMemo, useState } from "react";
import {
  Brain,
  Check,
  KeyRound,
  Loader2,
  Plus,
  RefreshCw,
  Server,
  Trash2,
  Wifi,
  X,
} from "lucide-react";
import type {
  DiscoveredModel,
  ModelOption,
  ProviderModelEntry,
  ProviderModelTogglePayload,
  ProviderModelToggleResponse,
  ProviderPreset,
  ProviderTestResult,
  ProviderUpsertPayload,
  SwarmConfig,
  ThinkLevel,
} from "../lib/protocol";

interface ModelsSettingsModalProps {
  open: boolean;
  providers: ModelOption[];
  presets: ProviderPreset[];
  activeProvider: string;
  activeModel: string;
  swarmConfig?: SwarmConfig;
  onToggleMultiProviderRouting?: (enabled: boolean) => Promise<void>;
  onClose: () => void;
  onUpsertProvider: (payload: ProviderUpsertPayload) => Promise<void>;
  onDeleteProvider: (name: string) => Promise<void>;
  onTestProvider: (name: string) => Promise<ProviderTestResult>;
  onDiscoverModels?: (provider: string) => Promise<DiscoveredModel[]>;
  onToggleProviderModel?: (
    payload: ProviderModelTogglePayload,
  ) => Promise<ProviderModelToggleResponse>;
  onSelectModel: (provider: string, model?: string) => Promise<void>;
}

function formatContextBadge(tokens?: number | null): string | null {
  if (!tokens || tokens <= 0) return null;
  if (tokens >= 1_000_000) {
    const m = tokens / 1_000_000;
    return `${Number.isInteger(m) ? m.toFixed(0) : m.toFixed(1)}M`;
  }
  if (tokens >= 1_000) {
    return `${Math.round(tokens / 1_000)}k`;
  }
  return `${tokens}`;
}

interface ProviderFormState {
  isNew: boolean;
  name: string;
  preset: string;
  kind: string;
  baseUrl: string;
  model: string;
  keyMode: "env" | "local";
  apiKeyEnv: string;
  apiKey: string;
  hasSavedKey: boolean;
  fallback: string;
  contextWindow: string;
  supportsTools: boolean;
  supportsThinking: boolean;
}

function isLocalProvider(opt: ModelOption, presets: ProviderPreset[]): boolean {
  if (opt.kind === "mock" || opt.kind === "ollama") return true;
  if (opt.preset) {
    const p = presets.find((pr) => pr.id === opt.preset);
    if (p) return p.is_local;
  }
  const url = (opt.base_url ?? "").toLowerCase();
  return (
    url.includes("127.0.0.1") ||
    url.includes("localhost") ||
    url.includes("0.0.0.0")
  );
}

function formFromProvider(opt: ModelOption): ProviderFormState {
  return {
    isNew: false,
    name: opt.id,
    preset: opt.preset ?? "",
    kind: opt.kind || "openai_compatible",
    baseUrl: opt.base_url ?? "",
    model: opt.model ?? "",
    keyMode: opt.has_api_key && !opt.api_key_env ? "local" : "env",
    apiKeyEnv: opt.api_key_env ?? "",
    apiKey: "",
    hasSavedKey: !!opt.has_api_key,
    fallback: opt.fallback ?? "",
    contextWindow: opt.context_window ? String(opt.context_window) : "32768",
    supportsTools: opt.supports_tools ?? true,
    supportsThinking: opt.supports_thinking ?? false,
  };
}

function emptyNewForm(presets: ProviderPreset[]): ProviderFormState {
  const first = presets[0];
  if (first) {
    return {
      isNew: true,
      name: first.id,
      preset: first.id,
      kind: first.kind,
      baseUrl: first.default_base_url,
      model: first.default_model,
      keyMode: first.default_api_key_env ? "env" : "local",
      apiKeyEnv: first.default_api_key_env ?? "",
      apiKey: "",
      hasSavedKey: false,
      fallback: "",
      contextWindow: String(first.default_context_window || 32768),
      supportsTools: first.supports_tools,
      supportsThinking: first.supports_thinking,
    };
  }
  return {
    isNew: true,
    name: "",
    preset: "",
    kind: "openai_compatible",
    baseUrl: "http://127.0.0.1:11434/v1",
    model: "",
    keyMode: "env",
    apiKeyEnv: "",
    apiKey: "",
    hasSavedKey: false,
    fallback: "",
    contextWindow: "32768",
    supportsTools: true,
    supportsThinking: false,
  };
}

export function ModelsSettingsModal({
  open,
  providers,
  presets,
  activeProvider,
  activeModel,
  swarmConfig,
  onToggleMultiProviderRouting,
  onClose,
  onUpsertProvider,
  onDeleteProvider,
  onTestProvider,
  onDiscoverModels,
  onToggleProviderModel,
  onSelectModel,
}: ModelsSettingsModalProps) {
  const [selectedId, setSelectedId] = useState<string | "__new__">(activeProvider || "__new__");
  const [form, setForm] = useState<ProviderFormState>(() => emptyNewForm(presets));
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [fetchingModels, setFetchingModels] = useState(false);
  const [togglingModelId, setTogglingModelId] = useState<string | null>(null);
  const [manualModelId, setManualModelId] = useState("");
  const [discoveredByProvider, setDiscoveredByProvider] = useState<
    Record<string, DiscoveredModel[]>
  >({});
  const [statusMsg, setStatusMsg] = useState<{ kind: "ok" | "err"; text: string } | null>(null);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, onClose]);

  useEffect(() => {
    if (!open) return;
    setStatusMsg(null);
    const initial =
      providers.find((p) => p.id === activeProvider) ?? providers[0] ?? null;
    if (initial) {
      setSelectedId(initial.id);
      setForm(formFromProvider(initial));
    } else {
      setSelectedId("__new__");
      setForm(emptyNewForm(presets));
    }
  }, [open, activeProvider, providers, presets]);

  const { localProviders, cloudProviders } = useMemo(() => {
    const local: ModelOption[] = [];
    const cloud: ModelOption[] = [];
    for (const p of providers) {
      if (isLocalProvider(p, presets)) {
        local.push(p);
      } else {
        cloud.push(p);
      }
    }
    return { localProviders: local, cloudProviders: cloud };
  }, [providers, presets]);

  const currentProviderOption = useMemo(
    () =>
      !form.isNew
        ? providers.find((p) => p.id === form.name.trim() || p.provider === form.name.trim()) ?? null
        : null,
    [providers, form.isNew, form.name],
  );

  interface CombinedModelRow {
    id: string;
    displayName?: string | null;
    enabled: boolean;
    isConfigured: boolean;
    contextWindow?: number | null;
    maxOutputTokens?: number | null;
    supportsTools?: boolean | null;
    supportsThinking?: boolean | null;
    supportedThinkLevels?: ThinkLevel[];
  }

  const combinedModelRows = useMemo<CombinedModelRow[]>(() => {
    if (form.isNew) return [];
    const pName = form.name.trim();
    const configured: ProviderModelEntry[] = currentProviderOption?.models ?? [];
    const discovered: DiscoveredModel[] = discoveredByProvider[pName] ?? [];
    const map = new Map<string, CombinedModelRow>();

    for (const m of configured) {
      map.set(m.id, {
        id: m.id,
        displayName: m.display_name,
        enabled: m.enabled,
        isConfigured: true,
        contextWindow: m.context_window,
        maxOutputTokens: m.max_output_tokens,
        supportsTools: m.supports_tools,
        supportsThinking: m.supports_thinking,
        supportedThinkLevels: m.supported_think_levels,
      });
    }

    if (map.size === 0 && currentProviderOption?.model) {
      map.set(currentProviderOption.model, {
        id: currentProviderOption.model,
        enabled: true,
        isConfigured: true,
        contextWindow: currentProviderOption.context_window,
        maxOutputTokens: currentProviderOption.max_output_tokens,
        supportsTools: currentProviderOption.supports_tools,
        supportsThinking: currentProviderOption.supports_thinking,
        supportedThinkLevels: currentProviderOption.supported_think_levels,
      });
    }

    for (const dm of discovered) {
      const existing = map.get(dm.id);
      if (existing) {
        map.set(dm.id, {
          ...existing,
          displayName: existing.displayName ?? dm.display_name,
          contextWindow: existing.contextWindow ?? dm.context_window,
          maxOutputTokens: existing.maxOutputTokens ?? dm.max_output_tokens,
          supportsTools: existing.supportsTools ?? dm.supports_tools,
          supportsThinking: existing.supportsThinking ?? dm.supports_thinking,
          supportedThinkLevels:
            existing.supportedThinkLevels && existing.supportedThinkLevels.length > 0
              ? existing.supportedThinkLevels
              : dm.supported_think_levels,
        });
      } else {
        map.set(dm.id, {
          id: dm.id,
          displayName: dm.display_name,
          enabled: false,
          isConfigured: false,
          contextWindow: dm.context_window,
          maxOutputTokens: dm.max_output_tokens,
          supportsTools: dm.supports_tools,
          supportsThinking: dm.supports_thinking,
          supportedThinkLevels: dm.supported_think_levels,
        });
      }
    }

    return Array.from(map.values());
  }, [form.isNew, form.name, currentProviderOption, discoveredByProvider]);

  if (!open) return null;

  const selectExisting = (opt: ModelOption) => {
    setSelectedId(opt.id);
    setForm(formFromProvider(opt));
    setStatusMsg(null);
  };

  const startNewProvider = () => {
    setSelectedId("__new__");
    setForm(emptyNewForm(presets));
    setStatusMsg(null);
  };

  const applyPreset = (presetId: string) => {
    const preset = presets.find((p) => p.id === presetId);
    if (!preset) {
      setForm((prev) => ({ ...prev, preset: "" }));
      return;
    }
    setForm((prev) => ({
      ...prev,
      preset: preset.id,
      name: prev.isNew ? preset.id : prev.name,
      kind: preset.kind,
      baseUrl: preset.default_base_url,
      model: preset.default_model,
      apiKeyEnv: preset.default_api_key_env ?? "",
      keyMode: preset.default_api_key_env ? "env" : prev.keyMode,
      contextWindow: String(preset.default_context_window || 32768),
      supportsTools: preset.supports_tools,
      supportsThinking: preset.supports_thinking,
    }));
  };

  const buildPayload = (): ProviderUpsertPayload => {
    const parsedCtx = Number.parseInt(form.contextWindow, 10);
    return {
      name: form.name.trim(),
      kind: form.kind.trim() || "openai_compatible",
      base_url: form.baseUrl.trim() || null,
      model: form.model.trim(),
      api_key: form.keyMode === "local" && form.apiKey.trim() ? form.apiKey.trim() : null,
      api_key_env:
        form.keyMode === "env" && form.apiKeyEnv.trim() ? form.apiKeyEnv.trim() : null,
      fallback: form.fallback.trim() || null,
      preset: form.preset.trim() || null,
      context_window: Number.isFinite(parsedCtx) && parsedCtx > 0 ? parsedCtx : null,
      supports_tools: form.supportsTools,
      supports_thinking: form.supportsThinking,
    };
  };

  const handleSave = async (): Promise<boolean> => {
    if (!form.name.trim() || !form.model.trim()) {
      setStatusMsg({ kind: "err", text: "Provider name and model are required." });
      return false;
    }
    setSaving(true);
    setStatusMsg(null);
    try {
      const payload = buildPayload();
      await onUpsertProvider(payload);
      setSelectedId(payload.name);
      setForm((prev) => ({
        ...prev,
        isNew: false,
        apiKey: "",
        hasSavedKey: prev.hasSavedKey || (prev.keyMode === "local" && !!prev.apiKey.trim()),
      }));
      setStatusMsg({ kind: "ok", text: `Saved provider "${payload.name}".` });
      return true;
    } catch (err) {
      setStatusMsg({
        kind: "err",
        text: err instanceof Error ? err.message : String(err),
      });
      return false;
    } finally {
      setSaving(false);
    }
  };

  const handleTest = async () => {
    setTesting(true);
    setStatusMsg(null);
    try {
      const saved = await handleSave();
      if (!saved) return;
      const pName = form.name.trim();
      const res = await onTestProvider(pName);
      if (res.ok) {
        if (res.discovered_models.length > 0) {
          setDiscoveredByProvider((prev) => ({
            ...prev,
            [pName]: res.discovered_models,
          }));
        }
        setStatusMsg({
          kind: "ok",
          text: `Connected in ${res.latency_ms}ms (${res.discovered_models.length} models found).`,
        });
      } else {
        setStatusMsg({
          kind: "err",
          text: res.error || "Connection test failed.",
        });
      }
    } catch (err) {
      setStatusMsg({
        kind: "err",
        text: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setTesting(false);
    }
  };

  const handleFetchModels = async () => {
    if (!onDiscoverModels || form.isNew || !form.name.trim()) return;
    const pName = form.name.trim();
    setFetchingModels(true);
    setStatusMsg(null);
    try {
      const models = await onDiscoverModels(pName);
      setDiscoveredByProvider((prev) => ({ ...prev, [pName]: models }));
      setStatusMsg({
        kind: "ok",
        text: `Fetched ${models.length} models from "${pName}".`,
      });
    } catch (err) {
      setStatusMsg({
        kind: "err",
        text: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setFetchingModels(false);
    }
  };

  const applyModelRowToForm = (row: CombinedModelRow) => {
    setForm((prev) => ({
      ...prev,
      model: row.id,
      contextWindow: row.contextWindow ? String(row.contextWindow) : prev.contextWindow,
      supportsTools: row.supportsTools ?? prev.supportsTools,
      supportsThinking: row.supportsThinking ?? prev.supportsThinking,
    }));
  };

  const handleToggleModel = async (row: CombinedModelRow) => {
    if (!onToggleProviderModel || form.isNew || !form.name.trim()) return;
    const pName = form.name.trim();
    const nextEnabled = !row.enabled;
    setTogglingModelId(row.id);
    setStatusMsg(null);
    try {
      await onToggleProviderModel({
        provider: pName,
        model: row.id,
        enabled: nextEnabled,
        display_name: row.displayName ?? undefined,
        context_window: row.contextWindow ?? undefined,
        max_output_tokens: row.maxOutputTokens ?? undefined,
        supports_tools: row.supportsTools ?? undefined,
        supports_thinking: row.supportsThinking ?? undefined,
        supported_think_levels: row.supportedThinkLevels,
      });
      if (nextEnabled) {
        applyModelRowToForm(row);
      }
    } catch (err) {
      setStatusMsg({
        kind: "err",
        text: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setTogglingModelId(null);
    }
  };

  const handleAddManualModel = async () => {
    const id = manualModelId.trim();
    if (!id || !onToggleProviderModel || form.isNew || !form.name.trim()) return;
    const pName = form.name.trim();
    setTogglingModelId(id);
    setStatusMsg(null);
    try {
      await onToggleProviderModel({
        provider: pName,
        model: id,
        enabled: true,
      });
      setManualModelId("");
      setStatusMsg({ kind: "ok", text: `Added model "${id}" to ${pName}.` });
    } catch (err) {
      setStatusMsg({
        kind: "err",
        text: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setTogglingModelId(null);
    }
  };

  const handleRemoveModel = async (modelId: string) => {
    if (!onToggleProviderModel || form.isNew || !form.name.trim()) return;
    const pName = form.name.trim();
    setTogglingModelId(modelId);
    setStatusMsg(null);
    try {
      await onToggleProviderModel({
        provider: pName,
        model: modelId,
        remove: true,
      });
    } catch (err) {
      setStatusMsg({
        kind: "err",
        text: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setTogglingModelId(null);
    }
  };

  const handleDelete = async () => {
    if (form.isNew || !form.name.trim()) return;
    setDeleting(true);
    setStatusMsg(null);
    try {
      await onDeleteProvider(form.name.trim());
      setStatusMsg({ kind: "ok", text: `Deleted provider "${form.name.trim()}".` });
      startNewProvider();
    } catch (err) {
      setStatusMsg({
        kind: "err",
        text: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setDeleting(false);
    }
  };

  const handleActivate = async (modelOverride?: string) => {
    const targetModel = (modelOverride ?? form.model).trim();
    if (!form.name.trim() || !targetModel) return;
    setSaving(true);
    try {
      if (form.isNew) {
        const ok = await handleSave();
        if (!ok) return;
      }
      await onSelectModel(form.name.trim(), targetModel);
      setForm((prev) => ({ ...prev, model: targetModel }));
      setStatusMsg({
        kind: "ok",
        text: `Active model switched to ${form.name.trim()}/${targetModel}.`,
      });
    } catch (err) {
      setStatusMsg({
        kind: "err",
        text: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setSaving(false);
    }
  };

  const fallbackChoices = providers.filter((p) => p.id !== form.name.trim());

  return (
    <div
      className="modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-labelledby="models-modal-title"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="modal-card modal-card-wide">
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            paddingBottom: 10,
            borderBottom: "1px solid var(--border-hairline)",
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <Server size={15} style={{ color: "var(--accent-cyan)" }} />
            <h2
              id="models-modal-title"
              style={{ margin: 0, fontSize: 14, fontWeight: 600 }}
            >
              Providers &amp; Models
            </h2>
            <span className="pill mono" style={{ fontSize: 11 }}>
              Active: {activeProvider}/{activeModel}
            </span>
          </div>
          <button
            type="button"
            className="icon-btn"
            aria-label="Close provider settings"
            onClick={onClose}
          >
            <X size={15} />
          </button>
        </div>

        {swarmConfig && onToggleMultiProviderRouting && (
          <div className="swarm-routing-compact">
            <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0, flex: 1 }}>
              <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <span style={{ fontSize: 12.5, fontWeight: 600 }}>
                  Multi-Provider Subagent Routing
                </span>
                <span
                  className="pill mono"
                  style={{
                    fontSize: 10,
                    color: swarmConfig.multi_provider_routing
                      ? "var(--accent-cyan)"
                      : "var(--text-muted)",
                    borderColor: swarmConfig.multi_provider_routing
                      ? "var(--border-accent)"
                      : "var(--border-hairline)",
                  }}
                >
                  {swarmConfig.multi_provider_routing ? "ON" : "OFF"}
                </span>
              </div>
              <span style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                Off: all subagents use your active model. On: orchestrator can route across
                healthy providers and auto-failover.
              </span>
            </div>
            <label className="switch-control" htmlFor="modal-multi-provider-toggle">
              <input
                id="modal-multi-provider-toggle"
                type="checkbox"
                role="switch"
                checked={swarmConfig.multi_provider_routing}
                onChange={(e) => void onToggleMultiProviderRouting(e.target.checked)}
              />
              <span className="switch-track" aria-hidden="true" />
              <span className="sr-only">Toggle Multi-Provider Subagent Routing</span>
            </label>
          </div>
        )}

        <div className="models-modal-body">
          {/* Left: Provider List */}
          <div className="models-modal-sidebar">
            <button
              type="button"
              className="btn btn-primary"
              style={{ width: "100%", marginBottom: 6 }}
              onClick={startNewProvider}
            >
              <Plus size={13} />
              Add Provider
            </button>

            {localProviders.length > 0 && (
              <>
                <div className="rail-section-header">Local</div>
                {localProviders.map((p) => {
                  const isSelected = selectedId === p.id;
                  const isAct = p.is_active || p.id === activeProvider;
                  return (
                    <button
                      key={p.id}
                      type="button"
                      className={`rail-item ${isSelected ? "active" : ""}`}
                      onClick={() => selectExisting(p)}
                    >
                      <span className="rail-item-main">
                        <span className={`status-dot ${isAct ? "online" : "offline"}`} />
                        <span className="rail-item-label mono" style={{ fontSize: 12 }}>
                          {p.id}
                        </span>
                      </span>
                      <span className="mono" style={{ fontSize: 10, color: "var(--text-muted)" }}>
                        {p.kind}
                      </span>
                    </button>
                  );
                })}
              </>
            )}

            {cloudProviders.length > 0 && (
              <>
                <div className="rail-section-header" style={{ marginTop: 6 }}>
                  Cloud
                </div>
                {cloudProviders.map((p) => {
                  const isSelected = selectedId === p.id;
                  const isAct = p.is_active || p.id === activeProvider;
                  return (
                    <button
                      key={p.id}
                      type="button"
                      className={`rail-item ${isSelected ? "active" : ""}`}
                      onClick={() => selectExisting(p)}
                    >
                      <span className="rail-item-main">
                        <span className={`status-dot ${isAct ? "online" : "offline"}`} />
                        <span className="rail-item-label mono" style={{ fontSize: 12 }}>
                          {p.id}
                        </span>
                      </span>
                      {p.has_api_key && (
                        <KeyRound size={11} style={{ color: "var(--emerald)", flexShrink: 0 }} />
                      )}
                    </button>
                  );
                })}
              </>
            )}
          </div>

          {/* Right: Editor Form */}
          <div className="models-modal-form">
            {presets.length > 0 && (
              <div className="form-field">
                <label htmlFor="provider-preset" className="form-label">
                  Preset Template
                </label>
                <select
                  id="provider-preset"
                  className="input-field"
                  value={form.preset}
                  onChange={(e) => applyPreset(e.target.value)}
                >
                  <option value="">Custom OpenAI-Compatible Endpoint</option>
                  {presets.map((pr) => (
                    <option key={pr.id} value={pr.id}>
                      {pr.label} ({pr.is_local ? "Local" : "Cloud"})
                    </option>
                  ))}
                </select>
              </div>
            )}

            <div className="form-grid-2">
              <div className="form-field">
                <label htmlFor="provider-name" className="form-label">
                  Provider Name
                </label>
                <input
                  id="provider-name"
                  type="text"
                  className="input-field mono"
                  value={form.name}
                  disabled={!form.isNew}
                  onChange={(e) => setForm((prev) => ({ ...prev, name: e.target.value }))}
                  placeholder="e.g. ollama, openrouter, openai"
                />
              </div>

              <div className="form-field">
                <label htmlFor="provider-kind" className="form-label">
                  Protocol Kind
                </label>
                <select
                  id="provider-kind"
                  className="input-field mono"
                  value={form.kind}
                  onChange={(e) => setForm((prev) => ({ ...prev, kind: e.target.value }))}
                >
                  <option value="openai_compatible">openai_compatible</option>
                  <option value="anthropic">anthropic</option>
                  <option value="gemini">gemini</option>
                  <option value="ollama">ollama</option>
                  <option value="mock">mock</option>
                </select>
              </div>
            </div>

            <div className="form-field">
              <label htmlFor="provider-base-url" className="form-label">
                Base URL
              </label>
              <input
                id="provider-base-url"
                type="text"
                className="input-field mono"
                value={form.baseUrl}
                onChange={(e) => setForm((prev) => ({ ...prev, baseUrl: e.target.value }))}
                placeholder="https://api.openai.com/v1 or http://127.0.0.1:11434/v1"
              />
            </div>

            <div className="form-grid-2">
              <div className="form-field">
                <label htmlFor="provider-model" className="form-label">
                  Default Model
                </label>
                <input
                  id="provider-model"
                  type="text"
                  className="input-field mono"
                  value={form.model}
                  onChange={(e) => setForm((prev) => ({ ...prev, model: e.target.value }))}
                  placeholder="e.g. qwen3.5-9b, gpt-4o"
                />
              </div>

              <div className="form-field">
                <label htmlFor="provider-ctx" className="form-label">
                  Context Window (tokens)
                </label>
                <input
                  id="provider-ctx"
                  type="number"
                  min={1024}
                  step={1024}
                  className="input-field mono"
                  value={form.contextWindow}
                  onChange={(e) =>
                    setForm((prev) => ({ ...prev, contextWindow: e.target.value }))
                  }
                />
              </div>
            </div>

            {/* Credentials */}
            <div className="form-field">
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                }}
              >
                <span className="form-label">Authentication</span>
                <div className="segmented-track" role="radiogroup" aria-label="API key source">
                  <button
                    type="button"
                    role="radio"
                    aria-checked={form.keyMode === "env"}
                    className={`segmented-btn ${form.keyMode === "env" ? "active" : ""}`}
                    style={{ padding: "2px 8px", fontSize: 11 }}
                    onClick={() => setForm((prev) => ({ ...prev, keyMode: "env" }))}
                  >
                    Env Var
                  </button>
                  <button
                    type="button"
                    role="radio"
                    aria-checked={form.keyMode === "local"}
                    className={`segmented-btn ${form.keyMode === "local" ? "active" : ""}`}
                    style={{ padding: "2px 8px", fontSize: 11 }}
                    onClick={() => setForm((prev) => ({ ...prev, keyMode: "local" }))}
                  >
                    Local Key
                  </button>
                </div>
              </div>

              {form.keyMode === "env" ? (
                <>
                  <label htmlFor="provider-key-env" className="sr-only">
                    API Key Environment Variable
                  </label>
                  <input
                    id="provider-key-env"
                    type="text"
                    className="input-field mono"
                    value={form.apiKeyEnv}
                    onChange={(e) =>
                      setForm((prev) => ({ ...prev, apiKeyEnv: e.target.value }))
                    }
                    placeholder="e.g. OPENAI_API_KEY (leave blank for local servers)"
                  />
                </>
              ) : (
                <>
                  <label htmlFor="provider-key-secret" className="sr-only">
                    Local API Key
                  </label>
                  <input
                    id="provider-key-secret"
                    type="password"
                    className="input-field mono"
                    value={form.apiKey}
                    onChange={(e) => setForm((prev) => ({ ...prev, apiKey: e.target.value }))}
                    placeholder={
                      form.hasSavedKey
                        ? "Saved locally — enter new key to replace"
                        : "Paste API key (stored locally in ~/.fero)"
                    }
                  />
                </>
              )}
            </div>

            <div className="form-grid-2">
              <div className="form-field">
                <label htmlFor="provider-fallback" className="form-label">
                  Fallback Provider
                </label>
                <select
                  id="provider-fallback"
                  className="input-field mono"
                  value={form.fallback}
                  onChange={(e) => setForm((prev) => ({ ...prev, fallback: e.target.value }))}
                >
                  <option value="">None</option>
                  {fallbackChoices.map((p) => (
                    <option key={p.id} value={p.id}>
                      {p.id} ({p.model})
                    </option>
                  ))}
                </select>
              </div>

              <div
                className="form-field"
                style={{ justifyContent: "flex-end", gap: 8, flexDirection: "row", alignItems: "center" }}
              >
                <label
                  htmlFor="provider-tools"
                  style={{ display: "inline-flex", alignItems: "center", gap: 6, fontSize: 12, cursor: "pointer" }}
                >
                  <input
                    id="provider-tools"
                    type="checkbox"
                    checked={form.supportsTools}
                    onChange={(e) =>
                      setForm((prev) => ({ ...prev, supportsTools: e.target.checked }))
                    }
                  />
                  Tools
                </label>
                <label
                  htmlFor="provider-thinking"
                  style={{ display: "inline-flex", alignItems: "center", gap: 6, fontSize: 12, cursor: "pointer" }}
                >
                  <input
                    id="provider-thinking"
                    type="checkbox"
                    checked={form.supportsThinking}
                    onChange={(e) =>
                      setForm((prev) => ({ ...prev, supportsThinking: e.target.checked }))
                    }
                  />
                  Thinking
                </label>
              </div>
            </div>

            {/* Status & Discovered Models */}
            {statusMsg && (
              <div
                role="status"
                className={`notice-line ${statusMsg.kind === "err" ? "error" : ""}`}
                style={{
                  borderLeftColor:
                    statusMsg.kind === "ok" ? "var(--emerald)" : "var(--crimson)",
                  color:
                    statusMsg.kind === "ok" ? "var(--emerald-text)" : "var(--crimson-text)",
                }}
              >
                {statusMsg.text}
              </div>
            )}

            {!form.isNew && (
              <div className="discovered-models-box">
                <div
                  className="rail-section-header"
                  style={{
                    padding: "0 0 6px",
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 8,
                  }}
                >
                  <span>
                    Models for this Provider ({combinedModelRows.filter((r) => r.enabled).length}{" "}
                    enabled / {combinedModelRows.length} total)
                  </span>
                  {onDiscoverModels && (
                    <button
                      type="button"
                      className="btn"
                      style={{ padding: "3px 8px", fontSize: 11 }}
                      disabled={fetchingModels || testing}
                      onClick={() => void handleFetchModels()}
                    >
                      {fetchingModels ? (
                        <Loader2 size={11} className="spin" />
                      ) : (
                        <RefreshCw size={11} />
                      )}
                      Fetch Models from API
                    </button>
                  )}
                </div>

                {onToggleProviderModel && (
                  <div style={{ display: "flex", gap: 6, marginBottom: 8 }}>
                    <input
                      type="text"
                      className="input-field mono"
                      style={{ flex: 1, fontSize: 11.5, padding: "4px 8px" }}
                      value={manualModelId}
                      onChange={(e) => setManualModelId(e.target.value)}
                      placeholder="Add model ID manually (e.g. qwen3.5-9b, deepseek/deepseek-r1)"
                      aria-label="Manual model ID"
                      onKeyDown={(e) => {
                        if (e.key === "Enter" && manualModelId.trim()) {
                          e.preventDefault();
                          void handleAddManualModel();
                        }
                      }}
                    />
                    <button
                      type="button"
                      className="btn"
                      style={{ padding: "4px 9px", fontSize: 11.5 }}
                      disabled={!manualModelId.trim() || togglingModelId !== null}
                      onClick={() => void handleAddManualModel()}
                    >
                      <Plus size={12} />
                      Add Model ID
                    </button>
                  </div>
                )}

                {combinedModelRows.length === 0 ? (
                  <div style={{ fontSize: 11.5, color: "var(--text-muted)", padding: "6px 2px" }}>
                    No models listed yet. Fetch from API or add a model ID above.
                  </div>
                ) : (
                  <div className="discovered-models-list">
                    {combinedModelRows.map((row) => {
                      const ctxBadge = formatContextBadge(row.contextWindow);
                      const isRowActive =
                        activeProvider === form.name.trim() && activeModel === row.id;
                      const isBusy = togglingModelId === row.id;
                      return (
                        <div
                          key={row.id}
                          className={`discovered-model-row ${isRowActive ? "active" : ""}`}
                        >
                          <button
                            type="button"
                            className="tree-row mono"
                            style={{ flex: 1, fontSize: 11.5, minWidth: 0 }}
                            onClick={() => applyModelRowToForm(row)}
                            title={row.id}
                          >
                            <span
                              style={{
                                overflow: "hidden",
                                textOverflow: "ellipsis",
                                whiteSpace: "nowrap",
                              }}
                            >
                              {row.id}
                            </span>
                          </button>

                          <div
                            style={{
                              display: "inline-flex",
                              alignItems: "center",
                              gap: 6,
                              flexShrink: 0,
                            }}
                          >
                            {ctxBadge && (
                              <span
                                className="pill mono"
                                style={{ fontSize: 10, padding: "1px 5px" }}
                                title={`Context window: ${row.contextWindow} tokens`}
                              >
                                {ctxBadge}
                              </span>
                            )}
                            {row.supportsThinking && (
                              <span
                                className="pill mono"
                                style={{
                                  fontSize: 10,
                                  padding: "1px 5px",
                                  color: "var(--accent-cyan)",
                                  borderColor: "var(--border-accent)",
                                }}
                                title="Supports extended thinking"
                              >
                                <Brain size={10} />
                                Think
                              </span>
                            )}

                            {onToggleProviderModel && (
                              <label
                                className="switch-control"
                                title={row.enabled ? "Disable model" : "Enable model"}
                              >
                                <input
                                  type="checkbox"
                                  role="switch"
                                  checked={row.enabled}
                                  disabled={isBusy}
                                  onChange={() => void handleToggleModel(row)}
                                  aria-label={`Toggle ${row.id}`}
                                />
                                <span className="switch-track" aria-hidden="true" />
                              </label>
                            )}

                            <button
                              type="button"
                              className={`btn ${isRowActive ? "btn-primary" : ""}`}
                              style={{ padding: "2px 7px", fontSize: 10.5 }}
                              disabled={saving}
                              onClick={() => void handleActivate(row.id)}
                            >
                              {isRowActive ? "Active" : "Set Active"}
                            </button>

                            {onToggleProviderModel && row.isConfigured && (
                              <button
                                type="button"
                                className="icon-btn"
                                title={`Remove ${row.id}`}
                                aria-label={`Remove ${row.id}`}
                                disabled={isBusy}
                                onClick={() => void handleRemoveModel(row.id)}
                              >
                                <Trash2 size={11} />
                              </button>
                            )}
                          </div>
                        </div>
                      );
                    })}
                  </div>
                )}
              </div>
            )}

            {/* Footer Action Row */}
            <div
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 8,
                paddingTop: 8,
                borderTop: "1px solid var(--border-hairline)",
                marginTop: "auto",
              }}
            >
              <div>
                {!form.isNew && form.name !== "mock" && (
                  <button
                    type="button"
                    className="btn btn-danger"
                    disabled={deleting || saving || testing}
                    onClick={() => void handleDelete()}
                  >
                    <Trash2 size={12} />
                    Delete
                  </button>
                )}
              </div>

              <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                <button
                  type="button"
                  className="btn"
                  disabled={testing || saving || !form.name.trim() || !form.model.trim()}
                  onClick={() => void handleTest()}
                >
                  {testing ? <Loader2 size={12} className="spin" /> : <Wifi size={12} />}
                  Test Connection
                </button>
                <button
                  type="button"
                  className="btn"
                  disabled={saving || testing || !form.name.trim() || !form.model.trim()}
                  onClick={() => void handleSave()}
                >
                  Save
                </button>
                <button
                  type="button"
                  className="btn btn-primary"
                  disabled={saving || testing || !form.name.trim() || !form.model.trim()}
                  onClick={() => void handleActivate()}
                >
                  <Check size={12} />
                  Set Active
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
