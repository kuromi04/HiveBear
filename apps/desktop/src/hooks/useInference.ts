import { useCallback, useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import type { ChatMessage, LoadedModel, ModelInfo } from "../types";
import { userTextMessage, assistantMessage, systemMessage } from "../types";
import {
  cancelStreamChat,
  listLoadedModels,
  loadModel,
  streamChat,
  unloadModel,
} from "../lib/invoke";

export function useLoadedModels() {
  const [models, setModels] = useState<ModelInfo[]>([]);

  const refresh = useCallback(async () => {
    try { setModels(await listLoadedModels()); } catch { /* ignore */ }
  }, []);

  useEffect(() => { refresh(); }, [refresh]);

  return { models, refresh };
}

export function useModelLoader() {
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async (
    modelPath: string, contextLength?: number, gpuLayers?: number,
  ): Promise<LoadedModel | null> => {
    setLoading(true);
    setError(null);
    try { return await loadModel(modelPath, contextLength, gpuLayers); }
    catch (e) { setError(errorText(e)); return null; }
    finally { setLoading(false); }
  }, []);

  const unload = useCallback(async (handleId: number) => {
    await unloadModel(handleId);
  }, []);

  return { loading, error, load, unload };
}

export interface DisplayMessage {
  role: "user" | "assistant" | "system" | "tool";
  content: string;
  toolCall?: { name: string; arguments: string; callId: string };
  toolCallId?: string;
}

interface ChatStreamEventPayload {
  stream_id: string;
  conversation_id: string | null;
  kind: "token" | "status" | "error" | "done";
  text: string;
}

interface ConvSession {
  messages: DisplayMessage[];
  streaming: boolean;
  status: string;
  buffer: string;
  activeStreamId: string | null;
  stopped: boolean;
  errorShown: boolean;
}

const DRAFT_KEY = "__draft__";
const convSessions = new Map<string, ConvSession>();
const listeners = new Set<() => void>();
let globalListenerReady = false;

function keyFor(convId: string | null | undefined): string {
  return convId && convId.trim() ? convId : DRAFT_KEY;
}

function getOrCreateSession(convKey: string): ConvSession {
  let s = convSessions.get(convKey);
  if (!s) {
    s = {
      messages: [],
      streaming: false,
      status: "",
      buffer: "",
      activeStreamId: null,
      stopped: false,
      errorShown: false,
    };
    convSessions.set(convKey, s);
  }
  return s;
}

function notifySubscribers() {
  for (const fn of listeners) {
    fn();
  }
}

function findSessionByStreamId(streamId: string): ConvSession | undefined {
  for (const s of convSessions.values()) {
    if (s.activeStreamId === streamId) {
      return s;
    }
  }
  return undefined;
}

function ensureGlobalStreamListener() {
  if (globalListenerReady) return;
  globalListenerReady = true;

  void listen<ChatStreamEventPayload>("chat-stream-event", (event) => {
    const p = event.payload;
    if (!p || !p.stream_id) return;
    const session = findSessionByStreamId(p.stream_id);
    if (!session || session.stopped) return;

    if (p.kind === "token") {
      session.buffer += p.text;
      const updated = [...session.messages];
      if (updated.length > 0 && updated[updated.length - 1].role === "assistant") {
        updated[updated.length - 1] = { role: "assistant", content: session.buffer };
      } else {
        updated.push({ role: "assistant", content: session.buffer });
      }
      session.messages = updated;
      notifySubscribers();
    } else if (p.kind === "status") {
      session.status = p.text ?? "";
      notifySubscribers();
    } else if (p.kind === "error") {
      session.errorShown = true;
      const errText = session.buffer
        ? `${session.buffer}\n\n[Error: ${p.text}]`
        : `Error: ${p.text}`;
      const updated = [...session.messages];
      if (updated.length > 0 && updated[updated.length - 1].role === "assistant") {
        updated[updated.length - 1] = { role: "assistant", content: errText };
      } else {
        updated.push({ role: "assistant", content: errText });
      }
      session.messages = updated;
      notifySubscribers();
    } else if (p.kind === "done") {
      session.status = "";
      notifySubscribers();
    }
  });
}

export function isConversationStreaming(conversationId: string | null | undefined): boolean {
  const s = convSessions.get(keyFor(conversationId));
  return Boolean(s?.streaming);
}

function errorText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

function makeStreamId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }
  return `stream-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
}

export function useChat(handleId: number | null, conversationId: string | null = null) {
  const [, setTick] = useState(0);
  const currentKey = keyFor(conversationId);

  useEffect(() => {
    ensureGlobalStreamListener();
    const rerender = () => setTick((n) => n + 1);
    listeners.add(rerender);
    return () => {
      listeners.delete(rerender);
    };
  }, []);

  const currentSession = getOrCreateSession(currentKey);

  const setMessages = useCallback((
    updater: DisplayMessage[] | ((prev: DisplayMessage[]) => DisplayMessage[]),
    targetConvId?: string | null,
  ) => {
    const k = targetConvId !== undefined ? keyFor(targetConvId) : currentKey;
    const s = getOrCreateSession(k);
    // Never clobber an actively streaming session with stale DB rows when switching back
    if (s.streaming) return;
    s.messages = typeof updater === "function" ? updater(s.messages) : updater;
    notifySubscribers();
  }, [currentKey]);

  const clear = useCallback((targetConvId?: string | null) => {
    const k = targetConvId !== undefined ? keyFor(targetConvId) : DRAFT_KEY;
    const s = getOrCreateSession(k);
    if (!s.streaming) {
      s.messages = [];
      s.buffer = "";
      s.status = "";
      notifySubscribers();
    }
  }, []);

  const stop = useCallback((targetConvId?: string | null) => {
    const k = targetConvId !== undefined ? keyFor(targetConvId) : currentKey;
    const s = getOrCreateSession(k);
    const sid = s.activeStreamId;
    s.stopped = true;
    s.activeStreamId = null;
    s.status = "";
    if (s.buffer && s.messages.length > 0 && s.messages[s.messages.length - 1].role === "assistant") {
      const updated = [...s.messages];
      updated[updated.length - 1] = { role: "assistant", content: s.buffer };
      s.messages = updated;
    }
    s.streaming = false;
    notifySubscribers();
    if (sid) {
      void cancelStreamChat(sid);
    }
  }, [currentKey]);

  const send = useCallback(async (
    text: string,
    opts?: { temperature?: number; maxTokens?: number; conversationId?: string | null; systemPrompt?: string },
  ): Promise<string | null> => {
    const targetConvId = opts?.conversationId !== undefined ? opts.conversationId : conversationId;
    const targetKey = keyFor(targetConvId);
    const session = getOrCreateSession(targetKey);

    if (!handleId || session.streaming) return null;

    // If another background conversation is still occupying the model engine,
    // gracefully stop that background stream in Rust so the new chat responds immediately
    // while keeping the background conversation's partial answer strictly inside its own session.
    for (const [otherKey, otherSession] of convSessions.entries()) {
      if (otherKey !== targetKey && otherSession.streaming && otherSession.activeStreamId) {
        const oldSid = otherSession.activeStreamId;
        otherSession.stopped = true;
        otherSession.activeStreamId = null;
        otherSession.streaming = false;
        otherSession.status = "";
        await cancelStreamChat(oldSid);
      }
    }

    // If we just promoted a draft chat into a persisted conversationId, migrate any draft history
    if (targetKey !== DRAFT_KEY) {
      const draft = convSessions.get(DRAFT_KEY);
      if (draft && !draft.streaming && session.messages.length === 0 && draft.messages.length > 0) {
        session.messages = [...draft.messages];
      }
      if (draft && !draft.streaming) {
        draft.messages = [];
        draft.buffer = "";
      }
    }

    const streamId = makeStreamId();
    const userMsg: DisplayMessage = { role: "user", content: text };
    const priorHistory = [...session.messages, userMsg];

    const chatMessages: ChatMessage[] = [
      ...(opts?.systemPrompt?.trim() ? [systemMessage(opts.systemPrompt.trim())] : []),
      ...priorHistory.map((m) => {
        switch (m.role) {
          case "system": return systemMessage(m.content);
          case "assistant": return assistantMessage(m.content);
          default: return userTextMessage(m.content);
        }
      }),
    ];

    session.messages = [...priorHistory, { role: "assistant", content: "" }];
    session.buffer = "";
    session.status = "";
    session.streaming = true;
    session.stopped = false;
    session.errorShown = false;
    session.activeStreamId = streamId;
    notifySubscribers();

    let fullReply: string | null = null;

    try {
      fullReply = await streamChat(
        handleId,
        chatMessages,
        opts?.temperature,
        opts?.maxTokens,
        streamId,
        targetConvId ?? undefined,
      );

      if (!session.stopped && !session.errorShown) {
        if ((fullReply ?? "").trim()) {
          const updated = [...session.messages];
          if (updated.length > 0 && updated[updated.length - 1].role === "assistant") {
            updated[updated.length - 1] = { role: "assistant", content: fullReply! };
            session.messages = updated;
          }
        } else {
          const updated = [...session.messages];
          if (updated.length > 0 && updated[updated.length - 1].role === "assistant") {
            updated[updated.length - 1] = {
              role: "assistant",
              content:
                "Error: the model returned no output. Unload and load the model again, " +
                "or install a different model from the Model Browser.",
            };
            session.messages = updated;
          }
        }
      }
    } catch (e) {
      if (!session.stopped) {
        const updated = [...session.messages];
        if (updated.length > 0 && updated[updated.length - 1].role === "assistant") {
          updated[updated.length - 1] = { role: "assistant", content: `Error: ${errorText(e)}` };
          session.messages = updated;
        }
      }
    } finally {
      if (session.activeStreamId === streamId) {
        session.activeStreamId = null;
        session.status = "";
        session.streaming = false;
      }
      notifySubscribers();
    }

    if (session.stopped && session.buffer) {
      fullReply = session.buffer;
    }

    return fullReply;
  }, [handleId, conversationId]);

  const regenerate = useCallback(async (
    opts?: { temperature?: number; maxTokens?: number; systemPrompt?: string },
  ): Promise<string | null> => {
    const s = getOrCreateSession(currentKey);
    if (s.streaming || s.messages.length < 2) return null;
    const lastAssistant = s.messages[s.messages.length - 1];
    const lastUser = s.messages[s.messages.length - 2];
    if (lastAssistant.role !== "assistant" || lastUser.role !== "user") return null;

    s.messages = s.messages.slice(0, -2);
    notifySubscribers();
    return send(lastUser.content, { ...opts, conversationId });
  }, [currentKey, conversationId, send]);

  const editAndResend = useCallback(async (
    index: number,
    newText: string,
    opts?: { temperature?: number; maxTokens?: number; systemPrompt?: string },
  ): Promise<string | null> => {
    const s = getOrCreateSession(currentKey);
    if (s.streaming) return null;
    s.messages = s.messages.slice(0, index);
    notifySubscribers();
    return send(newText, { ...opts, conversationId });
  }, [currentKey, conversationId, send]);

  return {
    messages: currentSession.messages,
    streaming: currentSession.streaming,
    status: currentSession.status,
    send,
    stop: () => stop(conversationId),
    regenerate,
    editAndResend,
    clear,
    setMessages,
  };
}
