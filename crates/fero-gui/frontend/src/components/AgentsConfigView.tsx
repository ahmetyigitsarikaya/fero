import { useEffect, useMemo, useState } from "react";
import { Check, Plus, Save, Trash2 } from "lucide-react";
import type {
  AgentProfile,
  CapabilityDescriptor,
  IsolationMode,
  ModelPoolEntry,
  SwarmConfig,
  ThinkLevel,
} from "../lib/protocol";

interface AgentsConfigViewProps {
  profiles: AgentProfile[];
  capabilities: CapabilityDescriptor[];
  modelPool: ModelPoolEntry[];
  swarmConfig: SwarmConfig;
  onUpsertProfile: (profile: AgentProfile) => Promise<void>;
  onDeleteProfile: (name: string) => Promise<void>;
}

interface ProfileFormState {
  isNew: boolean;
  name: string;
  description: string;
  isolation: IsolationMode;
  thinkLevel: ThinkLevel;
  preloadSkills: string[];
  customSkillDraft: string;
  allowTools: string;
  denyTools: string;
  allowMcp: boolean;
  maxTurns: string;
  maxTokens: string;
  preferredProvider: string;
  preferredModel: string;
  fallbackModels: string;
  instructions: string;
  source: string;
}

const ISOLATION_MODES: { value: IsolationMode; label: string }[] = [
  { value: "readonly", label: "Read-only" },
  { value: "worktree", label: "Isolated Worktree" },
  { value: "shared_worktree", label: "Shared Worktree" },
  { value: "file_lease", label: "File Lease" },
];

const THINK_LEVELS: ThinkLevel[] = ["off", "low", "medium", "high"];

function formFromProfile(p: AgentProfile): ProfileFormState {
  return {
    isNew: false,
    name: p.name,
    description: p.description,
    isolation: p.isolation,
    thinkLevel: p.think_level ?? "off",
    preloadSkills: [...(p.preload_skills ?? [])],
    customSkillDraft: "",
    allowTools: (p.allow_tools ?? []).join(", "),
    denyTools: (p.deny_tools ?? []).join(", "),
    allowMcp: p.allow_mcp ?? true,
    maxTurns: p.max_turns ? String(p.max_turns) : "",
    maxTokens: p.max_tokens ? String(p.max_tokens) : "",
    preferredProvider: p.preferred_provider ?? "",
    preferredModel: p.preferred_model ?? "",
    fallbackModels: (p.fallback_models ?? []).join(", "),
    instructions: p.system_instructions || p.instructions || "",
    source: p.source || "project_fero",
  };
}

function emptyProfileForm(): ProfileFormState {
  return {
    isNew: true,
    name: "",
    description: "",
    isolation: "worktree",
    thinkLevel: "off",
    preloadSkills: [],
    customSkillDraft: "",
    allowTools: "",
    denyTools: "",
    allowMcp: true,
    maxTurns: "",
    maxTokens: "",
    preferredProvider: "",
    preferredModel: "",
    fallbackModels: "",
    instructions: "",
    source: "project_fero",
  };
}

function parseCsvList(raw: string): string[] {
  return raw
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean);
}

export function AgentsConfigView({
  profiles,
  capabilities,
  modelPool,
  swarmConfig,
  onUpsertProfile,
  onDeleteProfile,
}: AgentsConfigViewProps) {
  const [selectedName, setSelectedName] = useState<string | "__new__">(
    profiles[0]?.name ?? "__new__",
  );
  const [form, setForm] = useState<ProfileFormState>(() =>
    profiles[0] ? formFromProfile(profiles[0]) : emptyProfileForm(),
  );
  const [saving, setSaving] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [statusMsg, setStatusMsg] = useState<{ kind: "ok" | "err"; text: string } | null>(
    null,
  );

  useEffect(() => {
    if (selectedName === "__new__") return;
    const found = profiles.find((p) => p.name === selectedName);
    if (found) {
      setForm(formFromProfile(found));
    } else if (profiles[0]) {
      setSelectedName(profiles[0].name);
      setForm(formFromProfile(profiles[0]));
    }
  }, [profiles, selectedName]);

  const workspaceSkills = useMemo(() => {
    const names = new Set<string>();
    for (const c of capabilities) {
      if (c.kind === "skill") names.add(c.name);
    }
    for (const s of form.preloadSkills) {
      names.add(s);
    }
    return Array.from(names).sort((a, b) => a.localeCompare(b));
  }, [capabilities, form.preloadSkills]);

  const uniqueProviders = useMemo(() => {
    const map = new Map<string, string[]>();
    for (const entry of modelPool) {
      const list = map.get(entry.provider) ?? [];
      if (!list.includes(entry.model)) list.push(entry.model);
      map.set(entry.provider, list);
    }
    return map;
  }, [modelPool]);

  const toggleSkill = (skill: string) => {
    setForm((prev) => {
      const exists = prev.preloadSkills.includes(skill);
      return {
        ...prev,
        preloadSkills: exists
          ? prev.preloadSkills.filter((s) => s !== skill)
          : [...prev.preloadSkills, skill],
      };
    });
  };

  const addCustomSkill = () => {
    const trimmed = form.customSkillDraft.trim();
    if (!trimmed) return;
    setForm((prev) => ({
      ...prev,
      preloadSkills: prev.preloadSkills.includes(trimmed)
        ? prev.preloadSkills
        : [...prev.preloadSkills, trimmed],
      customSkillDraft: "",
    }));
  };

  const handleSave = async () => {
    const trimmedName = form.name.trim().toLowerCase().replace(/\s+/g, "-");
    if (!trimmedName) {
      setStatusMsg({ kind: "err", text: "Profile name is required." });
      return;
    }
    setSaving(true);
    setStatusMsg(null);
    try {
      const maxTurnsNum = Number.parseInt(form.maxTurns, 10);
      const maxTokensNum = Number.parseInt(form.maxTokens, 10);
      const payload: AgentProfile = {
        name: trimmedName,
        description: form.description.trim() || `${trimmedName} specialist agent`,
        isolation: form.isolation,
        preferred_provider: form.preferredProvider.trim() || null,
        preferred_model: form.preferredModel.trim() || null,
        fallback_models: parseCsvList(form.fallbackModels),
        think_level: form.thinkLevel,
        preload_skills: form.preloadSkills,
        allow_tools: parseCsvList(form.allowTools),
        deny_tools: parseCsvList(form.denyTools),
        allow_mcp: form.allowMcp,
        max_turns: Number.isFinite(maxTurnsNum) && maxTurnsNum > 0 ? maxTurnsNum : null,
        max_tokens: Number.isFinite(maxTokensNum) && maxTokensNum > 0 ? maxTokensNum : null,
        system_instructions: form.instructions,
        source: "project_fero",
      };
      await onUpsertProfile(payload);
      setSelectedName(trimmedName);
      setStatusMsg({
        kind: "ok",
        text: `Saved profile "${trimmedName}" to .fero/agents/${trimmedName}.md`,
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

  const handleDelete = async () => {
    if (form.isNew || !form.name.trim()) return;
    setDeleting(true);
    setStatusMsg(null);
    try {
      await onDeleteProfile(form.name.trim());
      setStatusMsg({ kind: "ok", text: `Deleted project override "${form.name.trim()}".` });
      if (profiles[0] && profiles[0].name !== form.name.trim()) {
        setSelectedName(profiles[0].name);
      } else {
        setSelectedName("__new__");
        setForm(emptyProfileForm());
      }
    } catch (err) {
      setStatusMsg({
        kind: "err",
        text: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setDeleting(false);
    }
  };

  const providerModels = form.preferredProvider
    ? uniqueProviders.get(form.preferredProvider) ?? []
    : [];

  return (
    <div className="swarm-split-grid">
      {/* Left: Profile List */}
      <section className="card-surface swarm-list-pane" aria-label="Agent profiles">
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            marginBottom: 10,
          }}
        >
          <span className="rail-section-header" style={{ padding: 0 }}>
            Agent Profiles ({profiles.length})
          </span>
          <button
            type="button"
            className="btn btn-primary"
            style={{ padding: "3px 8px", fontSize: 11.5 }}
            onClick={() => {
              setSelectedName("__new__");
              setForm(emptyProfileForm());
              setStatusMsg(null);
            }}
          >
            <Plus size={12} />
            New Profile
          </button>
        </div>

        <div className="swarm-run-list">
          {profiles.map((p) => {
            const active = selectedName === p.name;
            return (
              <button
                key={p.name}
                type="button"
                className={`swarm-run-item ${active ? "active" : ""}`}
                onClick={() => {
                  setSelectedName(p.name);
                  setForm(formFromProfile(p));
                  setStatusMsg(null);
                }}
              >
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 6,
                    width: "100%",
                  }}
                >
                  <span className="mono" style={{ fontWeight: 600, fontSize: 12.5 }}>
                    {p.name}
                  </span>
                  <span className="pill mono" style={{ fontSize: 10 }}>
                    {p.source}
                  </span>
                </div>
                <span
                  style={{
                    fontSize: 11.5,
                    color: "var(--text-secondary)",
                    textAlign: "left",
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                    width: "100%",
                  }}
                >
                  {p.description}
                </span>
                <div style={{ display: "flex", gap: 6, flexWrap: "wrap", marginTop: 2 }}>
                  <span className="pill mono" style={{ fontSize: 10 }}>
                    {p.isolation}
                  </span>
                  {p.preload_skills.length > 0 && (
                    <span className="pill mono" style={{ fontSize: 10 }}>
                      {p.preload_skills.length} skill{p.preload_skills.length === 1 ? "" : "s"}
                    </span>
                  )}
                </div>
              </button>
            );
          })}
        </div>
      </section>

      {/* Right: Profile Editor */}
      <section className="card-surface swarm-inspector-pane" aria-label="Agent profile editor">
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            paddingBottom: 10,
            borderBottom: "1px solid var(--border-hairline)",
          }}
        >
          <div>
            <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
              {form.isNew ? "New Agent Profile" : `Edit Profile: ${form.name}`}
            </h3>
            <span style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
              Persisted as Markdown + YAML frontmatter in{" "}
              <span className="mono">.fero/agents/{form.name || "<name>"}.md</span>
            </span>
          </div>
          <div style={{ display: "flex", gap: 6 }}>
            {!form.isNew && form.source !== "builtin" && (
              <button
                type="button"
                className="btn btn-danger"
                disabled={deleting || saving}
                onClick={() => void handleDelete()}
              >
                <Trash2 size={12} />
                Delete
              </button>
            )}
            <button
              type="button"
              className="btn btn-primary"
              disabled={saving || !form.name.trim()}
              onClick={() => void handleSave()}
            >
              <Save size={12} />
              {saving ? "Saving..." : "Save Profile"}
            </button>
          </div>
        </div>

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

        <div className="form-grid-2">
          <div className="form-field">
            <label htmlFor="agent-prof-name" className="form-label">
              Profile Name
            </label>
            <input
              id="agent-prof-name"
              type="text"
              className="input-field mono"
              value={form.name}
              disabled={!form.isNew}
              onChange={(e) => setForm((prev) => ({ ...prev, name: e.target.value }))}
              placeholder="e.g. rust-auditor, ui-builder"
            />
          </div>

          <div className="form-field">
            <label htmlFor="agent-prof-isolation" className="form-label">
              Isolation Mode
            </label>
            <select
              id="agent-prof-isolation"
              className="input-field"
              value={form.isolation}
              onChange={(e) =>
                setForm((prev) => ({
                  ...prev,
                  isolation: e.target.value as IsolationMode,
                }))
              }
            >
              {ISOLATION_MODES.map((m) => (
                <option key={m.value} value={m.value}>
                  {m.label}
                </option>
              ))}
            </select>
          </div>
        </div>

        <div className="form-field">
          <label htmlFor="agent-prof-desc" className="form-label">
            Description
          </label>
          <input
            id="agent-prof-desc"
            type="text"
            className="input-field"
            value={form.description}
            onChange={(e) => setForm((prev) => ({ ...prev, description: e.target.value }))}
            placeholder="Concise summary of this specialist's responsibilities"
          />
        </div>

        {/* Preload Skills */}
        <div className="form-field">
          <span className="form-label">Preloaded Workspace Skills</span>
          <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
            {workspaceSkills.map((skill) => {
              const selected = form.preloadSkills.includes(skill);
              return (
                <button
                  key={skill}
                  type="button"
                  aria-pressed={selected}
                  className={`swarm-chip mono ${selected ? "active" : ""}`}
                  onClick={() => toggleSkill(skill)}
                >
                  {selected && <Check size={11} />}
                  {skill}
                </button>
              );
            })}
            {workspaceSkills.length === 0 && (
              <span style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
                No workspace skills indexed yet. Add a skill name below.
              </span>
            )}
          </div>
          <div style={{ display: "flex", gap: 6, marginTop: 4 }}>
            <input
              type="text"
              className="input-field mono"
              style={{ flex: 1 }}
              aria-label="Add custom skill name"
              value={form.customSkillDraft}
              onChange={(e) =>
                setForm((prev) => ({ ...prev, customSkillDraft: e.target.value }))
              }
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  addCustomSkill();
                }
              }}
              placeholder="Add skill name..."
            />
            <button type="button" className="btn" onClick={addCustomSkill}>
              Add Skill
            </button>
          </div>
        </div>

        {/* Tool Constraints & Limits */}
        <div className="form-grid-2">
          <div className="form-field">
            <label htmlFor="agent-prof-allow" className="form-label">
              Allow Tools (CSV, empty = all)
            </label>
            <input
              id="agent-prof-allow"
              type="text"
              className="input-field mono"
              value={form.allowTools}
              onChange={(e) => setForm((prev) => ({ ...prev, allowTools: e.target.value }))}
              placeholder="read_file, grep, ast_map"
            />
          </div>

          <div className="form-field">
            <label htmlFor="agent-prof-deny" className="form-label">
              Deny Tools (CSV)
            </label>
            <input
              id="agent-prof-deny"
              type="text"
              className="input-field mono"
              value={form.denyTools}
              onChange={(e) => setForm((prev) => ({ ...prev, denyTools: e.target.value }))}
              placeholder="run_shell, write_file"
            />
          </div>
        </div>

        <div className="form-grid-3">
          <div className="form-field">
            <label htmlFor="agent-prof-think" className="form-label">
              Think Level
            </label>
            <select
              id="agent-prof-think"
              className="input-field mono"
              value={form.thinkLevel}
              onChange={(e) =>
                setForm((prev) => ({
                  ...prev,
                  thinkLevel: e.target.value as ThinkLevel,
                }))
              }
            >
              {THINK_LEVELS.map((lvl) => (
                <option key={lvl} value={lvl}>
                  {lvl}
                </option>
              ))}
            </select>
          </div>

          <div className="form-field">
            <label htmlFor="agent-prof-turns" className="form-label">
              Max Turns
            </label>
            <input
              id="agent-prof-turns"
              type="number"
              min={1}
              max={100}
              className="input-field mono"
              value={form.maxTurns}
              onChange={(e) => setForm((prev) => ({ ...prev, maxTurns: e.target.value }))}
              placeholder={String(swarmConfig.default_subagent_max_turns)}
            />
          </div>

          <div className="form-field">
            <label htmlFor="agent-prof-tokens" className="form-label">
              Max Tokens
            </label>
            <input
              id="agent-prof-tokens"
              type="number"
              min={2000}
              step={2000}
              className="input-field mono"
              value={form.maxTokens}
              onChange={(e) => setForm((prev) => ({ ...prev, maxTokens: e.target.value }))}
              placeholder={String(swarmConfig.default_subagent_max_tokens)}
            />
          </div>
        </div>

        <label
          htmlFor="agent-prof-mcp"
          style={{
            display: "inline-flex",
            alignItems: "center",
            gap: 8,
            fontSize: 12.5,
            cursor: "pointer",
          }}
        >
          <input
            id="agent-prof-mcp"
            type="checkbox"
            checked={form.allowMcp}
            onChange={(e) => setForm((prev) => ({ ...prev, allowMcp: e.target.checked }))}
          />
          Allow MCP tools for this profile
        </label>

        {/* Optional Model Routing Preferences */}
        <div
          className="swarm-subcard"
          style={{ opacity: swarmConfig.multi_provider_routing ? 1 : 0.7 }}
        >
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              marginBottom: 8,
            }}
          >
            <span className="form-label" style={{ margin: 0 }}>
              Preferred Model Routing (Optional)
            </span>
            <span className="pill mono" style={{ fontSize: 10 }}>
              {swarmConfig.multi_provider_routing ? "Routing ON" : "Routing OFF (uses active model)"}
            </span>
          </div>

          <div className="form-grid-2">
            <div className="form-field">
              <label htmlFor="agent-prof-provider" className="form-label">
                Preferred Provider
              </label>
              <select
                id="agent-prof-provider"
                className="input-field mono"
                disabled={!swarmConfig.multi_provider_routing}
                value={form.preferredProvider}
                onChange={(e) =>
                  setForm((prev) => ({
                    ...prev,
                    preferredProvider: e.target.value,
                    preferredModel: "",
                  }))
                }
              >
                <option value="">Auto / Active Session</option>
                {Array.from(uniqueProviders.keys()).map((prov) => (
                  <option key={prov} value={prov}>
                    {prov}
                  </option>
                ))}
              </select>
            </div>

            <div className="form-field">
              <label htmlFor="agent-prof-model" className="form-label">
                Preferred Model
              </label>
              <input
                id="agent-prof-model"
                type="text"
                list="agent-prof-model-options"
                className="input-field mono"
                disabled={!swarmConfig.multi_provider_routing}
                value={form.preferredModel}
                onChange={(e) =>
                  setForm((prev) => ({ ...prev, preferredModel: e.target.value }))
                }
                placeholder="e.g. gpt-4o, claude-sonnet-4"
              />
              <datalist id="agent-prof-model-options">
                {providerModels.map((m) => (
                  <option key={m} value={m} />
                ))}
              </datalist>
            </div>
          </div>

          <div className="form-field" style={{ marginTop: 8 }}>
            <label htmlFor="agent-prof-fallbacks" className="form-label">
              Fallback Models (CSV, provider/model)
            </label>
            <input
              id="agent-prof-fallbacks"
              type="text"
              className="input-field mono"
              disabled={!swarmConfig.multi_provider_routing}
              value={form.fallbackModels}
              onChange={(e) =>
                setForm((prev) => ({ ...prev, fallbackModels: e.target.value }))
              }
              placeholder="openai/gpt-4.1-mini, local/qwen3-8b"
            />
          </div>
        </div>

        {/* System Instructions */}
        <div className="form-field" style={{ flex: 1 }}>
          <label htmlFor="agent-prof-instructions" className="form-label">
            System Instructions
          </label>
          <textarea
            id="agent-prof-instructions"
            className="input-field mono"
            rows={7}
            style={{ resize: "vertical", minHeight: 120 }}
            value={form.instructions}
            onChange={(e) => setForm((prev) => ({ ...prev, instructions: e.target.value }))}
            placeholder="Role-specific system prompt injected when this specialist spawns..."
          />
        </div>
      </section>
    </div>
  );
}
