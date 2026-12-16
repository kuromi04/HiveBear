import { useCallback, useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";
import { isConversationStreaming, useChat, useLoadedModels, useModelLoader } from "../hooks/useInference";
import { useInstalledModels } from "../hooks/useRegistry";
import { useConversations } from "../hooks/useConversations";
import ChatMessage from "../components/ChatMessage";
import ChatInput from "../components/ChatInput";
import ConversationDrawer from "../components/ConversationDrawer";
import { DEFAULT_CHAT_PARAMS, type ChatParams } from "../components/ChatParamsPanel";
import type { DisplayMessage } from "../hooks/useInference";
import { PanelLeft, Plus, Loader, Sparkles, Globe, RefreshCw, Flag, Trash2, Plug } from "lucide-react";
import { authorizeAgentUse, connectCloudModel, connectMeshPeer, createAndPublishAgent, deleteMyAgent, discoverMeshPeers, listAgents, listMcpServers, removeMcpServer, reportAgent, saveMcpServer, testMcpServer, type DiscoveredMeshPeer } from "../lib/invoke";
import type { AgentProfile, McpServerConfig } from "../types";
import { EmptyState } from "../components/ui";

export default function Chat() {
  const navigate = useNavigate();
  const { models: loaded, refresh: refreshLoaded } = useLoadedModels();
  const { models: installed } = useInstalledModels();
  const { loading: modelLoading, error: loadError, load } = useModelLoader();
  const [activeHandleId, setActiveHandleId] = useState<number | null>(null);
  // Conversation persistence (must come before useChat so streams bind to activeId)
  const {
    conversations, activeId, setActiveId, loading: convsLoading,
    create, remove, rename, getMessages, addMessage, refresh: refreshConvs,
  } = useConversations();
  const { messages, streaming, status, send, stop, regenerate, editAndResend, clear, setMessages } =
    useChat(activeHandleId, activeId);
  const [input, setInput] = useState("");
  const [chatParams, setChatParams] = useState<ChatParams>({ ...DEFAULT_CHAT_PARAMS });
  const [agents, setAgents] = useState<AgentProfile[]>([]);
  const [selectedAgentId, setSelectedAgentId] = useState<string>("general");

  // Persist selected agent per conversation
  useEffect(() => {
    if (!activeId) return;
    try {
      const raw = localStorage.getItem("conv_agent_map");
      if (raw) {
        const map = JSON.parse(raw) as Record<string, string>;
        if (map[activeId]) {
          setSelectedAgentId(map[activeId]);
        }
      }
    } catch { /* ignore */ }
  }, [activeId]);

  const handleSelectAgent = useCallback((agentId: string) => {
    setSelectedAgentId(agentId);
    if (!activeId) return;
    try {
      const raw = localStorage.getItem("conv_agent_map");
      const map = raw ? (JSON.parse(raw) as Record<string, string>) : {};
      map[activeId] = agentId;
      localStorage.setItem("conv_agent_map", JSON.stringify(map));
    } catch { /* ignore */ }
  }, [activeId]);
  const [showAgentModal, setShowAgentModal] = useState(false);
  const [agentName, setAgentName] = useState("");
  const [agentArea, setAgentArea] = useState("");
  const [agentDesc, setAgentDesc] = useState("");
  const [agentPrompt, setAgentPrompt] = useState("");
  const [agentTemp, setAgentTemp] = useState(0.5);
  const [agentPublish, setAgentPublish] = useState(true);
  const [agentPricingMode, setAgentPricingMode] = useState<"free" | "karma" | "paid">("free");
  const [agentPriceKarma, setAgentPriceKarma] = useState(5);
  const [agentPriceUsd, setAgentPriceUsd] = useState(4.99);
  const [agentSaving, setAgentSaving] = useState(false);
  const [showIntegrationsModal, setShowIntegrationsModal] = useState(false);
  const [cloudModelSpec, setCloudModelSpec] = useState("openai/gpt-4o-mini");
  const [cloudApiKey, setCloudApiKey] = useState("");
  const [cloudConnecting, setCloudConnecting] = useState(false);
  const [mcpServers, setMcpServers] = useState<McpServerConfig[]>([]);
  const [mcpName, setMcpName] = useState("");
  const [mcpUrl, setMcpUrl] = useState("");
  const [mcpSaving, setMcpSaving] = useState(false);
  const bottomRef = useRef<HTMLDivElement>(null);

  const refreshMcp = useCallback(() => {
    listMcpServers().then((s) => { if (Array.isArray(s)) setMcpServers(s); }).catch(() => {});
  }, []);

  useEffect(() => {
    refreshMcp();
  }, [refreshMcp]);

  const refreshAgents = useCallback(() => {
    listAgents()
      .then((list) => {
        if (Array.isArray(list) && list.length > 0) setAgents(list);
      })
      .catch(() => { /* ignore */ });
  }, []);

  useEffect(() => {
    refreshAgents();
  }, [refreshAgents]);

  const handleSaveAgent = useCallback(async () => {
    if (!agentName.trim() || !agentArea.trim() || !agentPrompt.trim()) return;
    setAgentSaving(true);
    try {
      const created = await createAndPublishAgent({
        name: agentName,
        area: agentArea,
        description: agentDesc,
        systemPrompt: agentPrompt,
        temperature: agentTemp,
        publishToMesh: agentPublish,
        pricingMode: agentPricingMode,
        priceKarma: agentPricingMode === "karma" ? agentPriceKarma : 0,
        priceUsd: agentPricingMode === "paid" ? agentPriceUsd : 0,
      });
      setSelectedAgentId(created.id);
      setShowAgentModal(false);
      setAgentName("");
      setAgentArea("");
      setAgentDesc("");
      setAgentPrompt("");
      refreshAgents();
    } catch {
      // toast handled by invoke()
    } finally {
      setAgentSaving(false);
    }
  }, [agentName, agentArea, agentDesc, agentPrompt, agentTemp, agentPublish, agentPricingMode, agentPriceKarma, agentPriceUsd, refreshAgents]);

  const activeAgent = agents.find((a) => a.id === selectedAgentId) ?? null;

  // Mesh PC connection state
  const [showMeshModal, setShowMeshModal] = useState(false);
  const [meshPeerInput, setMeshPeerInput] = useState("192.168.0.4:7878");
  const [meshModelName, setMeshModelName] = useState("");
  const [meshConnecting, setMeshConnecting] = useState(false);
  const [meshError, setMeshError] = useState<string | null>(null);
  const [discoveredPeers, setDiscoveredPeers] = useState<DiscoveredMeshPeer[]>([]);
  const [discoveringPeers, setDiscoveringPeers] = useState(false);

  const scanMeshPeers = useCallback(async () => {
    setDiscoveringPeers(true);
    try {
      const peers = await discoverMeshPeers();
      setDiscoveredPeers(peers);
      if (peers.length > 0) {
        const first = peers[0];
        setMeshPeerInput(first.addr);
        if (first.serving_model_id) {
          setMeshModelName(first.serving_model_id);
        }
      }
    } catch {
      // ignore discovery errors
    } finally {
      setDiscoveringPeers(false);
    }
  }, []);

  useEffect(() => {
    if (showMeshModal || loaded.length === 0) {
      scanMeshPeers();
    }
  }, [showMeshModal, loaded.length, scanMeshPeers]);

  const handleConnectPeerDirect = useCallback(async (peerAddr: string, peerModel?: string | null) => {
    if (!peerAddr.trim()) return;
    setMeshConnecting(true);
    setMeshError(null);
    try {
      const res = await connectMeshPeer(peerAddr.trim(), peerModel?.trim() || undefined);
      setActiveHandleId(res.handle_id);
      await refreshLoaded();
      setShowMeshModal(false);
    } catch (err: any) {
      setMeshError(typeof err === "string" ? err : err?.message || "Error al conectar al nodo Mesh");
    } finally {
      setMeshConnecting(false);
    }
  }, [refreshLoaded]);

  const handleConnectMesh = useCallback(async () => {
    await handleConnectPeerDirect(meshPeerInput, meshModelName);
  }, [handleConnectPeerDirect, meshPeerInput, meshModelName]);

  // Conversation drawer (open by default on desktop, closed by default on mobile)
  const [drawerOpen, setDrawerOpen] = useState(() =>
    typeof window !== "undefined" ? window.innerWidth >= 768 : true
  );

  // Editing state
  const [editingIndex, setEditingIndex] = useState<number | null>(null);
  const [editText, setEditText] = useState("");

  useEffect(() => {
    if (loaded.length > 0 && activeHandleId === null) {
      let preferred: number | null = null;
      try {
        const saved = localStorage.getItem("preferred_handle_id");
        if (saved) {
          const parsed = Number(saved);
          if (loaded.some((m) => m.handle_id === parsed)) {
            preferred = parsed;
          }
          localStorage.removeItem("preferred_handle_id");
        }
      } catch { /* ignore */ }
      setActiveHandleId(preferred ?? loaded[0].handle_id);
    }
  }, [loaded, activeHandleId]);

  useEffect(() => {
    bottomRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [messages]);

  // Load messages when conversation changes (without clobbering background streams)
  useEffect(() => {
    if (!activeId) {
      clear(null);
      return;
    }
    if (isConversationStreaming(activeId)) {
      return;
    }
    const targetId = activeId;
    let cancelled = false;
    (async () => {
      try {
        const persisted = await getMessages(targetId);
        if (cancelled || isConversationStreaming(targetId)) return;
        const displayMsgs: DisplayMessage[] = persisted.map((m) => {
          const roleStr = String(m.role).toLowerCase();
          return {
            role: roleStr === "user" ? "user" : roleStr === "assistant" ? "assistant" : "system",
            content: m.content,
          };
        });
        setMessages(displayMsgs, targetId);
      } catch (e) {
        console.error("Failed to load messages:", e);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [activeId, getMessages, clear, setMessages]);

  const resolveAgentForTurn = useCallback(async (): Promise<{
    systemPrompt?: string;
    temperature: number;
  } | null> => {
    if (!activeAgent) {
      return { systemPrompt: undefined, temperature: chatParams.temperature };
    }
    try {
      const auth = await authorizeAgentUse(activeAgent.id);
      return {
        systemPrompt: auth.system_prompt?.trim() ? auth.system_prompt : activeAgent.system_prompt,
        temperature: auth.temperature ?? activeAgent.temperature,
      };
    } catch {
      return null;
    }
  }, [activeAgent, chatParams.temperature]);

  const handleSend = useCallback(async (text?: string) => {
    const msgText = (text ?? input).trim();
    if (!msgText) return;

    const agentTurn = await resolveAgentForTurn();
    if (!agentTurn) return;

    if (!text) setInput("");

    // Auto-create conversation if none is active
    let convId = activeId;
    if (!convId && loaded.length > 0) {
      const activeModel = loaded.find((m) => m.handle_id === activeHandleId);
      const modelName = activeModel ? activeModel.model_path.split(/[/\\]/).pop() || "chat" : "chat";
      const title = msgText.length > 40 ? msgText.slice(0, 40) + "..." : msgText;
      try {
        const conv = await create(title, modelName);
        convId = conv.id;
        try {
          const raw = localStorage.getItem("conv_agent_map");
          const map = raw ? (JSON.parse(raw) as Record<string, string>) : {};
          map[conv.id] = selectedAgentId;
          localStorage.setItem("conv_agent_map", JSON.stringify(map));
        } catch { /* ignore */ }
      } catch (err) {
        console.error("Failed to create conversation:", err);
      }
    }

    // Persist user message immediately to its own conversation
    if (convId) {
      try { await addMessage(convId, "user", msgText); } catch { /* ignore */ }
    }

    // Send via isolated stream (backend persists the assistant reply directly into convId)
    const assistantReply = await send(msgText, {
      temperature: agentTurn.temperature,
      maxTokens: chatParams.maxTokens,
      conversationId: convId,
      systemPrompt: agentTurn.systemPrompt,
    });

    if (convId && assistantReply) {
      refreshConvs();
    }
  }, [input, activeId, loaded, activeHandleId, create, addMessage, send, refreshConvs, chatParams, selectedAgentId, resolveAgentForTurn]);

  const handleLoadModel = useCallback(async (modelId: string) => {
    const result = await load(modelId);
    if (result) { setActiveHandleId(result.handle_id); refreshLoaded(); }
  }, [load, refreshLoaded]);

  const handleNewChat = useCallback(() => {
    setActiveId(null);
    clear(null);
    setDrawerOpen(false);
  }, [setActiveId, clear]);

  const handleSelectConversation = useCallback((id: string) => {
    setActiveId(id);
  }, [setActiveId]);

  const handleDeleteConversation = useCallback(async (id: string) => {
    try { await remove(id); } catch { /* ignore */ }
  }, [remove]);

  const handleRenameConversation = useCallback(async (id: string, title: string) => {
    try { await rename(id, title); } catch { /* ignore */ }
  }, [rename]);

  const handleRegenerate = useCallback(async () => {
    const agentTurn = await resolveAgentForTurn();
    if (!agentTurn) return;
    const reply = await regenerate({
      temperature: agentTurn.temperature,
      maxTokens: chatParams.maxTokens,
      systemPrompt: agentTurn.systemPrompt,
    });
    if (activeId && reply) {
      refreshConvs();
    }
  }, [regenerate, activeId, refreshConvs, chatParams, resolveAgentForTurn]);

  const handleStartEdit = useCallback((index: number) => {
    setEditingIndex(index);
    setEditText(messages[index].content);
  }, [messages]);

  const handleSubmitEdit = useCallback(async () => {
    if (editingIndex === null) return;
    const agentTurn = await resolveAgentForTurn();
    if (!agentTurn) return;
    const reply = await editAndResend(editingIndex, editText, {
      temperature: agentTurn.temperature,
      maxTokens: chatParams.maxTokens,
      systemPrompt: agentTurn.systemPrompt,
    });
    setEditingIndex(null);
    setEditText("");
    if (activeId && reply) {
      refreshConvs();
    }
  }, [editingIndex, editText, editAndResend, activeId, refreshConvs, chatParams, resolveAgentForTurn]);

  // Derive model name for display
  const activeModel = loaded.find((m) => m.handle_id === activeHandleId);
  const modelName = activeModel ? activeModel.model_path.split(/[/\\]/).pop() || "Model" : null;

  const loadedModelOptions = loaded.map((m) => ({
    handle_id: m.handle_id,
    label: m.model_path.split(/[/\\]/).pop() || "Model",
    engine: m.engine,
  }));

  const unloadedModels = installed
    .filter((im) => !loaded.some((lm) => lm.engine !== "Mesh" && lm.model_path.toLowerCase().includes(im.id.toLowerCase())))
    .map((im) => ({ id: im.id, name: im.name }));

  return (
    <div className="flex h-full w-full overflow-hidden">
      {/* Persistent Conversation Sidebar */}
      <ConversationDrawer
        open={drawerOpen}
        onClose={() => setDrawerOpen(false)}
        conversations={conversations}
        activeId={activeId}
        loading={convsLoading}
        onSelect={handleSelectConversation}
        onNew={handleNewChat}
        onDelete={handleDeleteConversation}
        onRename={handleRenameConversation}
      />

      {/* Main Chat Area */}
      <div className="relative flex flex-1 flex-col h-full overflow-hidden min-w-0">
        {/* Top bar */}
        <div className="flex shrink-0 items-center justify-between gap-2 border-b border-border px-3 py-2.5 sm:px-4">
          <div className="flex min-w-0 items-center gap-2">
            <button
              onClick={() => setDrawerOpen(!drawerOpen)}
              className="interactive-hover shrink-0 rounded-[var(--radius-md)] p-1.5 text-text-muted hover:bg-surface-raised hover:text-text-primary"
              title={drawerOpen ? "Ocultar panel" : "Ver historial de chats"}
            >
              <PanelLeft size={16} />
            </button>
            <h1 className="truncate text-sm font-medium text-text-primary">
              {activeId
                ? conversations.find((c) => c.id === activeId)?.title || "Chat"
                : "New Chat"}
            </h1>
          </div>
          <div className="flex shrink-0 items-center gap-1.5">
            {agents.length > 0 && (
              <div className="flex items-center gap-1">
                <select
                  value={selectedAgentId}
                  onChange={(e) => handleSelectAgent(e.target.value)}
                  title={activeAgent?.description || "Seleccionar agente especializado"}
                  className="max-w-[130px] sm:max-w-[170px] truncate rounded-[var(--radius-md)] border border-border bg-surface-raised px-2 py-1 text-xs font-medium text-text-primary outline-none focus:border-paw-500"
                >
                  {agents.map((ag) => (
                    <option key={ag.id} value={ag.id}>
                      {ag.pricing_mode === "paid"
                        ? `[PRO $${(ag.price_usd ?? 0).toFixed(0)}] `
                        : ag.pricing_mode === "karma"
                          ? `[${ag.price_karma ?? 0} K] `
                          : ""}
                      {ag.area}: {ag.name}
                    </option>
                  ))}
                </select>
                <button
                  onClick={refreshAgents}
                  className="interactive-hover rounded-[var(--radius-md)] p-1 text-text-muted hover:bg-surface-raised hover:text-text-primary"
                  title="Actualizar biblioteca de agentes"
                >
                  <RefreshCw size={12} />
                </button>
                {activeAgent && !activeAgent.is_builtin && activeAgent.is_owner && (
                  <button
                    onClick={async () => {
                      await deleteMyAgent(activeAgent.id);
                      handleSelectAgent("general");
                      refreshAgents();
                    }}
                    className="interactive-hover rounded-[var(--radius-md)] p-1 text-text-muted hover:bg-surface-raised hover:text-danger"
                    title="Eliminar mi agente"
                  >
                    <Trash2 size={12} />
                  </button>
                )}
                {activeAgent && !activeAgent.is_builtin && !activeAgent.is_owner && (
                  <button
                    onClick={async () => {
                      await reportAgent(activeAgent.id);
                      refreshAgents();
                    }}
                    className="interactive-hover rounded-[var(--radius-md)] p-1 text-text-muted hover:bg-surface-raised hover:text-warning"
                    title="Reportar agente por spam o fraude"
                  >
                    <Flag size={12} />
                  </button>
                )}
              </div>
            )}
            <button
              onClick={() => setShowAgentModal(true)}
              className="interactive-hover rounded-[var(--radius-md)] border border-border bg-surface-raised px-2 py-1 text-xs font-medium text-text-secondary hover:border-paw-500/40 hover:text-text-primary"
              title="Crear o publicar un agente especializado"
            >
              + Agente
            </button>
            <button
              onClick={() => setShowIntegrationsModal(true)}
              className="interactive-hover flex items-center gap-1 rounded-[var(--radius-md)] border border-border bg-surface-raised px-2 py-1 text-xs font-medium text-text-secondary hover:border-paw-500/40 hover:text-text-primary"
              title="Conectar API Cloud LLM o Servidores MCP"
            >
              <Plug size={12} />
              <span className="hidden sm:inline">MCP/Cloud</span>
            </button>
            <button
              onClick={() => setShowMeshModal(true)}
              className="interactive-hover flex items-center gap-1 rounded-[var(--radius-md)] border border-paw-500/30 bg-paw-500/10 px-2.5 py-1 text-xs font-medium text-paw-400 hover:bg-paw-500/20"
              title="Conectar a PC por Mesh"
            >
              <Globe size={13} />
              <span>PC Mesh</span>
            </button>
            <button
              onClick={handleNewChat}
              className="interactive-hover rounded-[var(--radius-md)] p-1.5 text-text-muted hover:bg-surface-raised hover:text-text-primary"
              title="New chat"
            >
              <Plus size={16} />
            </button>
          </div>
        </div>

      {/* Messages or empty state */}
      <div className="flex-1 overflow-y-auto px-3 py-4 sm:px-6 sm:py-6">
        {loaded.length === 0 ? (
          /* No model loaded */
          <div className="flex h-full items-center justify-center">
            <EmptyState
              icon={<Sparkles size={24} />}
              title="No model loaded"
              description={
                installed.length > 0
                  ? "Load one of your installed models to start chatting."
                  : "No models are installed yet. Download a GGUF model from the Model Browser to start chatting."
              }
              action={{
                label: installed.length > 0 ? "Install another model" : "Open Model Browser",
                onClick: () => navigate("/models"),
              }}
            >
              {installed.length > 0 ? (
                <div className="flex flex-wrap justify-center gap-2">
                  {installed.slice(0, 4).map((m) => (
                    <button
                      key={m.id}
                      disabled={modelLoading}
                      onClick={() => handleLoadModel(m.id)}
                      className="interactive-hover press-scale flex items-center gap-1.5 rounded-[var(--radius-md)] border border-border px-3 py-2 text-xs text-text-secondary hover:border-paw-500/30 hover:text-paw-400 disabled:opacity-50"
                    >
                      {modelLoading ? <Loader size={12} className="animate-spin" /> : null}
                      {m.name}
                    </button>
                  ))}
                </div>
              ) : null}
              {modelLoading && (
                <p className="text-xs text-text-muted">Loading model… this can take a minute.</p>
              )}
              {loadError && <p className="text-xs text-danger">{loadError}</p>}
              <div className="mt-4 flex w-full max-w-sm flex-col items-center gap-2">
                {discoveredPeers.length > 0 && (
                  <div className="w-full space-y-1.5 rounded-[var(--radius-md)] border border-paw-500/30 bg-paw-500/5 p-2.5 text-left">
                    <span className="block text-[11px] font-semibold text-paw-400">
                      Nodos PC detectados en tu red ({discoveredPeers.length}):
                    </span>
                    {discoveredPeers.slice(0, 3).map((peer) => (
                      <div
                        key={peer.node_id}
                        className="flex items-center justify-between gap-2 rounded bg-surface-raised px-2.5 py-1.5 text-xs"
                      >
                        <div className="min-w-0 flex-1">
                          <span className="block truncate font-medium text-text-primary">
                            {peer.serving_model_id || "Modelo en PC (Auto-detectar)"}
                          </span>
                          <span className="block truncate font-mono text-[10px] text-text-muted">
                            {peer.addr} • {peer.source}
                          </span>
                        </div>
                        <button
                          disabled={meshConnecting}
                          onClick={() => handleConnectPeerDirect(peer.addr, peer.serving_model_id)}
                          className="shrink-0 rounded bg-paw-500 px-2.5 py-1 text-[11px] font-medium text-black hover:bg-paw-400 disabled:opacity-50"
                        >
                          {meshConnecting ? "..." : "Conectar"}
                        </button>
                      </div>
                    ))}
                  </div>
                )}
                <span className="text-xs text-text-muted">¿Tu modelo está corriendo en la PC?</span>
                <button
                  onClick={() => setShowMeshModal(true)}
                  className="interactive-hover press-scale flex items-center gap-1.5 rounded-[var(--radius-md)] border border-paw-500/40 bg-paw-500/10 px-3 py-1.5 text-xs font-medium text-paw-400 hover:bg-paw-500/20"
                >
                  <Globe size={13} /> Conectar a PC vía Mesh P2P
                </button>
              </div>
            </EmptyState>
          </div>
        ) : messages.length === 0 ? (
          /* Empty conversation */
          <div className="flex h-full flex-col items-center justify-center">
            <div className="flex w-full max-w-md flex-col items-center gap-3 animate-[fade-in]">
              <div className="flex h-14 w-14 sm:h-16 sm:w-16 items-center justify-center rounded-[var(--radius-xl)] bg-paw-500/10">
                <Sparkles size={26} className="text-paw-500" />
              </div>
              <div className="text-center">
                <p className="text-sm font-medium text-text-primary">
                  {modelName ? `Chat with ${modelName}` : "What can I help you with?"}
                </p>
                <p className="mt-1 text-xs text-text-muted">
                  Try a suggestion or type your own message.
                </p>
              </div>

              <div className="mt-3 flex w-full flex-col gap-2">
                {[
                  { title: "Explain quantum computing", desc: "Break it down in simple terms" },
                  { title: "Write a Python sort function", desc: "With type hints and docstring" },
                  { title: "Compare Rust vs Go", desc: "Pros, cons, and use cases" },
                ].map((s) => (
                  <button
                    key={s.title}
                    onClick={() => handleSend(s.title + " — " + s.desc)}
                    className="interactive-hover press-scale rounded-[var(--radius-lg)] border border-border bg-surface-raised px-4 py-3 text-left hover:border-paw-500/30 hover:shadow-[var(--shadow-raised)]"
                  >
                    <span className="text-xs font-medium text-text-primary">{s.title}</span>
                    <span className="mt-0.5 block text-[11px] text-text-muted">{s.desc}</span>
                  </button>
                ))}
              </div>
            </div>
          </div>
        ) : (
          /* Messages */
          <div className="mx-auto max-w-2xl space-y-5 sm:space-y-6">
            {messages.map((msg, i) => {
              const isLastMessage = i === messages.length - 1;
              const isStreaming = streaming && isLastMessage && msg.role === "assistant";

              if (editingIndex === i && msg.role === "user") {
                return (
                  <div key={i} className="flex items-start gap-3">
                    <div className="flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-paw-500/15 text-paw-400 mt-0.5">
                      <span className="text-[10px] font-bold">You</span>
                    </div>
                    <div className="min-w-0 flex-1">
                      <textarea
                        value={editText}
                        onChange={(e) => setEditText(e.target.value)}
                        className="w-full resize-none rounded-[var(--radius-md)] border border-paw-500 bg-surface-raised px-3 py-2 text-sm outline-none focus:ring-2 focus:ring-paw-500/20"
                        rows={3}
                        autoFocus
                      />
                      <div className="mt-2 flex gap-2">
                        <button
                          onClick={handleSubmitEdit}
                          className="interactive-hover press-scale rounded-[var(--radius-md)] bg-paw-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-paw-600"
                        >
                          Save & Submit
                        </button>
                        <button
                          onClick={() => { setEditingIndex(null); setEditText(""); }}
                          className="interactive-hover rounded-[var(--radius-md)] px-3 py-1.5 text-xs text-text-muted hover:text-text-primary"
                        >
                          Cancel
                        </button>
                      </div>
                    </div>
                  </div>
                );
              }

              return (
                <ChatMessage
                  key={i}
                  message={msg}
                  streaming={isStreaming}
                  modelName={modelName || undefined}
                  onEdit={msg.role === "user" && !streaming ? () => handleStartEdit(i) : undefined}
                  onRegenerate={
                    msg.role === "assistant" && isLastMessage && !streaming
                      ? handleRegenerate
                      : undefined
                  }
                />
              );
            })}
            <div ref={bottomRef} />
          </div>
        )}
      </div>

      {streaming && status && (
        <div className="mx-3 mb-1 rounded-[var(--radius-md)] border border-paw-500/30 bg-paw-500/10 px-3 py-1.5 text-xs text-paw-400">
          {status}
        </div>
      )}

      {/* Input */}
      {loaded.length > 0 && (
        <ChatInput
          value={input}
          onChange={setInput}
          onSend={handleSend}
          onStop={stop}
          streaming={streaming}
          disabled={activeHandleId === null}
          modelName={modelName}
          loadedModels={loadedModelOptions}
          unloadedModels={unloadedModels}
          activeHandleId={activeHandleId}
          onModelChange={setActiveHandleId}
          onLoadInstalledModel={handleLoadModel}
          loadingModel={modelLoading}
          chatParams={chatParams}
          onChatParamsChange={setChatParams}
        />
      )}
      </div>

      {showMeshModal && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-3 sm:p-4 backdrop-blur-sm">
          <div className="max-h-[90dvh] w-full max-w-md overflow-y-auto rounded-[var(--radius-lg)] border border-border bg-surface-raised p-4 sm:p-5 shadow-xl">
            <div className="flex items-center justify-between gap-2">
              <h3 className="text-sm sm:text-base font-semibold text-text-primary flex items-center gap-2">
                <Globe size={18} className="text-paw-400 shrink-0" /> Conectar a PC por Mesh P2P
              </h3>
              <button
                onClick={scanMeshPeers}
                disabled={discoveringPeers}
                className="flex items-center gap-1 rounded border border-border bg-surface-overlay px-2 py-1 text-[11px] text-text-secondary hover:text-text-primary"
                title="Buscar PCs en la red"
              >
                <RefreshCw size={11} className={discoveringPeers ? "animate-spin" : ""} />
                <span>{discoveringPeers ? "Buscando…" : "Buscar PC"}</span>
              </button>
            </div>
            <p className="mt-1 text-xs text-text-muted">
              Usa el modelo ejecutándose en tu PC sin descargar nada ni consumir RAM en el móvil.
            </p>

            {discoveredPeers.length > 0 && (
              <div className="mt-3 space-y-1.5 rounded-[var(--radius-md)] border border-paw-500/30 bg-paw-500/5 p-2.5">
                <span className="block text-[11px] font-semibold text-paw-400">
                  Nodos PC encontrados ({discoveredPeers.length}):
                </span>
                {discoveredPeers.map((peer) => (
                  <div
                    key={peer.node_id}
                    className="flex items-center justify-between gap-2 rounded bg-surface-overlay px-2.5 py-2 text-xs"
                  >
                    <div className="min-w-0 flex-1">
                      <span className="block truncate font-medium text-text-primary">
                        {peer.serving_model_id || "Modelo en PC (Auto-detectar)"}
                      </span>
                      <span className="block truncate font-mono text-[10px] text-text-muted">
                        {peer.addr} ({peer.source})
                      </span>
                    </div>
                    <button
                      disabled={meshConnecting}
                      onClick={() => handleConnectPeerDirect(peer.addr, peer.serving_model_id)}
                      className="shrink-0 rounded-[var(--radius-md)] bg-paw-500 px-4 py-2 text-xs font-semibold text-black hover:bg-paw-400 disabled:opacity-50"
                    >
                      Conectar
                    </button>
                  </div>
                ))}
              </div>
            )}

            <div className="mt-4 space-y-3">
              <div>
                <label className="text-[11px] font-medium text-text-secondary">Dirección IP y Puerto del Nodo PC</label>
                <input
                  type="text"
                  value={meshPeerInput}
                  onChange={(e) => setMeshPeerInput(e.target.value)}
                  placeholder="ej. 192.168.0.4:7878"
                  className="mt-1 w-full rounded-[var(--radius-md)] border border-border bg-surface-overlay px-3 py-2 text-xs text-text-primary focus:border-paw-500 focus:outline-none"
                />
              </div>

              <div>
                <label className="text-[11px] font-medium text-text-secondary">
                  Modelo en PC (opcional — se detecta automáticamente si lo dejas vacío)
                </label>
                <input
                  type="text"
                  value={meshModelName}
                  onChange={(e) => setMeshModelName(e.target.value)}
                  placeholder="Auto-detectar modelo de la PC"
                  className="mt-1 w-full rounded-[var(--radius-md)] border border-border bg-surface-overlay px-3 py-2 text-xs text-text-primary focus:border-paw-500 focus:outline-none"
                />
              </div>

              {meshError && (
                <p className="text-xs text-danger">{meshError}</p>
              )}
            </div>

            <div className="mt-5 flex justify-end gap-2">
              <button
                disabled={meshConnecting}
                onClick={() => setShowMeshModal(false)}
                className="rounded-[var(--radius-md)] px-3 py-1.5 text-xs text-text-muted hover:bg-surface-overlay"
              >
                Cancelar
              </button>
              <button
                disabled={meshConnecting || !meshPeerInput.trim()}
                onClick={handleConnectMesh}
                className="flex items-center gap-1.5 rounded-[var(--radius-md)] bg-paw-500 px-4 py-1.5 text-xs font-medium text-black hover:bg-paw-400 disabled:opacity-50"
              >
                {meshConnecting ? <Loader size={12} className="animate-spin" /> : <Globe size={12} />}
                {meshConnecting ? "Conectando…" : "Conectar y Chatear"}
              </button>
            </div>
          </div>
        </div>
      )}
      {showAgentModal && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-3 sm:p-4 backdrop-blur-sm">
          <div className="max-h-[90dvh] w-full max-w-md overflow-y-auto rounded-[var(--radius-lg)] border border-border bg-surface-raised p-4 sm:p-5 shadow-xl">
            <h3 className="text-sm sm:text-base font-semibold text-text-primary">
              Crear y Publicar Agente Especializado
            </h3>
            <p className="mt-1 text-xs text-text-muted">
              Guarda tu agente en este dispositivo o publícalo en la red Mesh para que otros dispositivos lo usen.
            </p>
            <div className="mt-4 space-y-3">
              <div>
                <label className="text-[11px] font-medium text-text-secondary">Nombre del agente</label>
                <input
                  type="text"
                  value={agentName}
                  onChange={(e) => setAgentName(e.target.value)}
                  placeholder="ej. Experto en Contabilidad"
                  className="mt-1 w-full rounded-[var(--radius-md)] border border-border bg-surface-overlay px-3 py-2 text-xs text-text-primary focus:border-paw-500 focus:outline-none"
                />
              </div>
              <div>
                <label className="text-[11px] font-medium text-text-secondary">Área / Especialidad</label>
                <input
                  type="text"
                  value={agentArea}
                  onChange={(e) => setAgentArea(e.target.value)}
                  placeholder="ej. Finanzas, Legal, Soporte, DevOps"
                  className="mt-1 w-full rounded-[var(--radius-md)] border border-border bg-surface-overlay px-3 py-2 text-xs text-text-primary focus:border-paw-500 focus:outline-none"
                />
              </div>
              <div>
                <label className="text-[11px] font-medium text-text-secondary">Descripción corta (opcional)</label>
                <input
                  type="text"
                  value={agentDesc}
                  onChange={(e) => setAgentDesc(e.target.value)}
                  placeholder="¿Para qué sirve este agente?"
                  className="mt-1 w-full rounded-[var(--radius-md)] border border-border bg-surface-overlay px-3 py-2 text-xs text-text-primary focus:border-paw-500 focus:outline-none"
                />
              </div>
              <div>
                <label className="text-[11px] font-medium text-text-secondary">Instrucciones (System Prompt)</label>
                <textarea
                  rows={4}
                  value={agentPrompt}
                  onChange={(e) => setAgentPrompt(e.target.value)}
                  placeholder="Eres un especialista en..."
                  className="mt-1 w-full rounded-[var(--radius-md)] border border-border bg-surface-overlay px-3 py-2 text-xs text-text-primary focus:border-paw-500 focus:outline-none"
                />
              </div>
              <div className="flex items-center justify-between gap-3">
                <label className="text-[11px] font-medium text-text-secondary">
                  Temperatura ({agentTemp.toFixed(2)})
                </label>
                <input
                  type="range"
                  min={0}
                  max={1.5}
                  step={0.05}
                  value={agentTemp}
                  onChange={(e) => setAgentTemp(Number(e.target.value))}
                  className="w-36"
                />
              </div>
              <div className="space-y-2 rounded-[var(--radius-md)] border border-border bg-surface-overlay p-2.5">
                <label className="block text-[11px] font-medium text-text-secondary">
                  Modalidad en Biblioteca
                </label>
                <div className="grid grid-cols-3 gap-1.5">
                  <button
                    type="button"
                    onClick={() => setAgentPricingMode("free")}
                    className={`rounded px-2 py-1.5 text-[11px] font-medium border ${agentPricingMode === "free" ? "border-paw-500 bg-paw-500/15 text-paw-400" : "border-border text-text-muted"}`}
                  >
                    Gratis
                  </button>
                  <button
                    type="button"
                    onClick={() => setAgentPricingMode("karma")}
                    className={`rounded px-2 py-1.5 text-[11px] font-medium border ${agentPricingMode === "karma" ? "border-paw-500 bg-paw-500/15 text-paw-400" : "border-border text-text-muted"}`}
                  >
                    Por Karma
                  </button>
                  <button
                    type="button"
                    onClick={() => setAgentPricingMode("paid")}
                    className={`rounded px-2 py-1.5 text-[11px] font-medium border ${agentPricingMode === "paid" ? "border-paw-500 bg-paw-500/15 text-paw-400" : "border-border text-text-muted"}`}
                  >
                    De Pago ($)
                  </button>
                </div>
                {agentPricingMode === "karma" && (
                  <div className="flex items-center justify-between gap-2 pt-1">
                    <span className="text-[11px] text-text-muted">Karma por consulta:</span>
                    <input
                      type="number"
                      min={1}
                      max={1000}
                      value={agentPriceKarma}
                      onChange={(e) => setAgentPriceKarma(Number(e.target.value))}
                      className="w-24 rounded border border-border bg-surface-raised px-2 py-1 text-xs text-text-primary"
                    />
                  </div>
                )}
                {agentPricingMode === "paid" && (
                  <div className="flex items-center justify-between gap-2 pt-1">
                    <span className="text-[11px] text-text-muted">Precio mensual (USD):</span>
                    <input
                      type="number"
                      min={1}
                      max={999}
                      step={0.5}
                      value={agentPriceUsd}
                      onChange={(e) => setAgentPriceUsd(Number(e.target.value))}
                      className="w-24 rounded border border-border bg-surface-raised px-2 py-1 text-xs text-text-primary"
                    />
                  </div>
                )}
                {agentPricingMode !== "free" && (
                  <p className="text-[10px] text-paw-400">
                    Regla: para cobrar por un agente, primero debes tener al menos 1 agente gratuito publicado.
                  </p>
                )}
              </div>
              <label className="flex items-center gap-2 text-xs text-text-secondary cursor-pointer">
                <input
                  type="checkbox"
                  checked={agentPublish}
                  onChange={(e) => setAgentPublish(e.target.checked)}
                />
                <span>Publicar en la red Mesh (visible para otros dispositivos)</span>
              </label>
            </div>
            <div className="mt-5 flex justify-end gap-2">
              <button
                disabled={agentSaving}
                onClick={() => setShowAgentModal(false)}
                className="rounded-[var(--radius-md)] px-3 py-1.5 text-xs text-text-muted hover:bg-surface-overlay"
              >
                Cancelar
              </button>
              <button
                disabled={agentSaving || !agentName.trim() || !agentArea.trim() || !agentPrompt.trim()}
                onClick={handleSaveAgent}
                className="rounded-[var(--radius-md)] bg-paw-500 px-4 py-1.5 text-xs font-semibold text-black hover:bg-paw-400 disabled:opacity-50"
              >
                {agentSaving ? "Guardando…" : agentPublish ? "Guardar y Publicar" : "Guardar Local"}
              </button>
            </div>
          </div>
        </div>
      )}
      {showIntegrationsModal && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-3 sm:p-4 backdrop-blur-sm">
          <div className="max-h-[90dvh] w-full max-w-md overflow-y-auto rounded-[var(--radius-lg)] border border-border bg-surface-raised p-4 sm:p-5 shadow-xl space-y-4">
            <div className="flex items-center justify-between">
              <h3 className="text-sm sm:text-base font-semibold text-text-primary flex items-center gap-2">
                <Plug size={16} className="text-paw-400" /> Modelos Cloud &amp; Servidores MCP
              </h3>
              <button
                onClick={() => setShowIntegrationsModal(false)}
                className="rounded px-2 py-1 text-xs text-text-muted hover:bg-surface-overlay"
              >
                Cerrar
              </button>
            </div>

            <div className="space-y-2 rounded-[var(--radius-md)] border border-border bg-surface-overlay p-3">
              <span className="block text-xs font-semibold text-text-primary">Conectar LLM en la Nube (API)</span>
              <input
                type="text"
                value={cloudModelSpec}
                onChange={(e) => setCloudModelSpec(e.target.value)}
                placeholder="openai/gpt-4o-mini, gemini/gemini-2.5-flash, groq/llama-3.3-70b-versatile"
                className="w-full rounded border border-border bg-surface-raised px-2.5 py-1.5 text-xs text-text-primary"
              />
              <input
                type="password"
                value={cloudApiKey}
                onChange={(e) => setCloudApiKey(e.target.value)}
                placeholder="API Key (opcional si ya está guardada)"
                className="w-full rounded border border-border bg-surface-raised px-2.5 py-1.5 text-xs text-text-primary"
              />
              <button
                disabled={cloudConnecting || !cloudModelSpec.trim()}
                onClick={async () => {
                  setCloudConnecting(true);
                  try {
                    const m = await connectCloudModel(cloudModelSpec, cloudApiKey || undefined);
                    setActiveHandleId(m.handle_id);
                    await refreshLoaded();
                    setCloudApiKey("");
                    setShowIntegrationsModal(false);
                  } finally {
                    setCloudConnecting(false);
                  }
                }}
                className="w-full rounded bg-paw-500 px-3 py-1.5 text-xs font-semibold text-black hover:bg-paw-400 disabled:opacity-50"
              >
                {cloudConnecting ? "Conectando…" : "Conectar Modelo Cloud"}
              </button>
            </div>

            <div className="space-y-2 rounded-[var(--radius-md)] border border-border bg-surface-overlay p-3">
              <span className="block text-xs font-semibold text-text-primary">Servidores MCP (Herramientas)</span>
              {mcpServers.map((srv) => (
                <div key={srv.id} className="flex items-center justify-between gap-2 rounded bg-surface-raised px-2.5 py-1.5 text-xs">
                  <span className="truncate font-medium text-text-primary">{srv.name}</span>
                  <div className="flex items-center gap-1.5">
                    <button
                      onClick={() => testMcpServer(srv.id)}
                      className="rounded border border-border px-2 py-0.5 text-[10px] text-paw-400 hover:bg-surface-overlay"
                    >
                      Probar
                    </button>
                    <button
                      onClick={async () => {
                        const updated = await removeMcpServer(srv.id);
                        setMcpServers(updated);
                      }}
                      className="rounded border border-border px-2 py-0.5 text-[10px] text-danger hover:bg-surface-overlay"
                    >
                      Quitar
                    </button>
                  </div>
                </div>
              ))}
              <input
                type="text"
                value={mcpName}
                onChange={(e) => setMcpName(e.target.value)}
                placeholder="Nombre del servidor MCP (ej. CRM / Files)"
                className="w-full rounded border border-border bg-surface-raised px-2.5 py-1.5 text-xs text-text-primary"
              />
              <input
                type="text"
                value={mcpUrl}
                onChange={(e) => setMcpUrl(e.target.value)}
                placeholder="URL HTTP JSON-RPC (ej. http://127.0.0.1:3001/mcp)"
                className="w-full rounded border border-border bg-surface-raised px-2.5 py-1.5 text-xs text-text-primary"
              />
              <button
                disabled={mcpSaving || !mcpName.trim() || !mcpUrl.trim()}
                onClick={async () => {
                  setMcpSaving(true);
                  try {
                    const id = mcpName.toLowerCase().replace(/[^a-z0-9]+/g, "-");
                    const updated = await saveMcpServer({
                      id,
                      name: mcpName.trim(),
                      transport: { type: "http_post", url: mcpUrl.trim() },
                      enabled: true,
                    });
                    setMcpServers(updated);
                    setMcpName("");
                    setMcpUrl("");
                  } finally {
                    setMcpSaving(false);
                  }
                }}
                className="w-full rounded border border-paw-500/40 bg-paw-500/15 px-3 py-1.5 text-xs font-medium text-paw-400 hover:bg-paw-500/25 disabled:opacity-50"
              >
                {mcpSaving ? "Guardando…" : "Añadir Servidor MCP"}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
