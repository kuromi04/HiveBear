import { useCallback, useRef, useEffect, useState, type KeyboardEvent, type ChangeEvent } from "react";
import { Send, Square, Paperclip, X, FileText } from "lucide-react";
import ChatParamsPanel, { type ChatParams } from "./ChatParamsPanel";

interface AttachedItem {
  id: string;
  name: string;
  kind: "text" | "image";
  content: string;
  sizeBytes: number;
}

interface ChatInputProps {
  value: string;
  onChange: (value: string) => void;
  onSend: (overrideText?: string) => void;
  onStop: () => void;
  streaming: boolean;
  disabled: boolean;
  /** Currently selected model display name */
  modelName: string | null;
  /** All loaded models for the selector */
  loadedModels: Array<{ handle_id: number; label: string; engine: string }>;
  /** Downloaded local models not yet loaded into memory */
  unloadedModels?: Array<{ id: string; name: string }>;
  activeHandleId: number | null;
  onModelChange: (handleId: number) => void;
  onLoadInstalledModel?: (modelId: string) => void;
  loadingModel?: boolean;
  chatParams: ChatParams;
  onChatParamsChange: (params: ChatParams) => void;
}

export default function ChatInput({
  value,
  onChange,
  onSend,
  onStop,
  streaming,
  disabled,
  modelName,
  loadedModels,
  unloadedModels = [],
  activeHandleId,
  onModelChange,
  onLoadInstalledModel,
  loadingModel = false,
  chatParams,
  onChatParamsChange,
}: ChatInputProps) {
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const modelMenuRef = useRef<HTMLDivElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const [attachments, setAttachments] = useState<AttachedItem[]>([]);

  // Auto-resize textarea
  useEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = Math.min(el.scrollHeight, 200) + "px";
  }, [value]);

  // Focus on mount
  useEffect(() => {
    textareaRef.current?.focus();
  }, []);

  const handleFileChange = useCallback(async (e: ChangeEvent<HTMLInputElement>) => {
    const files = e.target.files;
    if (!files || files.length === 0) return;

    const next: AttachedItem[] = [];
    for (const file of Array.from(files)) {
      const id = `${file.name}-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
      if (file.type.startsWith("image/")) {
        const dataUrl = await new Promise<string>((resolve) => {
          const reader = new FileReader();
          reader.onload = () => resolve(typeof reader.result === "string" ? reader.result : "");
          reader.readAsDataURL(file);
        });
        next.push({ id, name: file.name, kind: "image", content: dataUrl, sizeBytes: file.size });
      } else {
        const rawText = await file.text();
        const maxChars = 60_000;
        const clipped = rawText.length > maxChars
          ? `${rawText.slice(0, maxChars)}\n... [truncado a ${maxChars} caracteres]`
          : rawText;
        next.push({ id, name: file.name, kind: "text", content: clipped, sizeBytes: file.size });
      }
    }
    setAttachments((prev) => [...prev, ...next]);
    e.target.value = "";
  }, []);

  const triggerSend = useCallback(() => {
    if (streaming || disabled) return;
    if (!value.trim() && attachments.length === 0) return;

    if (attachments.length === 0) {
      onSend();
      return;
    }

    const parts: string[] = [];
    for (const att of attachments) {
      if (att.kind === "text") {
        parts.push(`[Archivo adjunto: ${att.name}]\n\`\`\`\n${att.content}\n\`\`\``);
      } else {
        const kb = Math.max(1, Math.round(att.sizeBytes / 1024));
        parts.push(`[Imagen adjunta: ${att.name} (${kb} KB)]\n(Nota: si el modelo es local de solo texto, describe qué necesitas analizar; con modelos Cloud/multimodales se procesa directamente.)`);
      }
    }
    if (value.trim()) {
      parts.push(value.trim());
    }
    const combined = parts.join("\n\n");
    setAttachments([]);
    onChange("");
    onSend(combined);
  }, [attachments, disabled, onChange, onSend, streaming, value]);

  const handleKeyDown = useCallback(
    (e: KeyboardEvent<HTMLTextAreaElement>) => {
      if (e.key === "Enter" && !e.shiftKey) {
        e.preventDefault();
        triggerSend();
      }
    },
    [triggerSend],
  );

  const showModelSelector = loadedModels.length + unloadedModels.length > 1;

  return (
    <div className="shrink-0 border-t border-border px-3 py-2.5 sm:px-6 sm:py-4">
      <div className="mx-auto max-w-2xl">
        {/* Model badge + params row */}
        <div className="mb-2 flex items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-2">
            {modelName && (
              <div className="relative min-w-0" ref={modelMenuRef}>
                {showModelSelector ? (
                  <select
                    disabled={loadingModel}
                    value={activeHandleId != null ? String(activeHandleId) : ""}
                    onChange={(e) => {
                      const val = e.target.value;
                      if (val.startsWith("load:") && onLoadInstalledModel) {
                        onLoadInstalledModel(val.slice(5));
                      } else {
                        onModelChange(Number(val));
                      }
                    }}
                    className="interactive-hover max-w-[230px] truncate appearance-none rounded-[var(--radius-sm)] border border-border bg-surface-raised px-2 py-1 pr-6 text-[11px] font-medium text-text-secondary outline-none hover:border-paw-500/30 hover:text-text-primary focus:border-paw-500 disabled:opacity-50 sm:max-w-none"
                  >
                    {loadedModels.map((m) => (
                      <option key={m.handle_id} value={String(m.handle_id)}>
                        {m.label} ({m.engine})
                      </option>
                    ))}
                    {unloadedModels.map((im) => (
                      <option key={`load:${im.id}`} value={`load:${im.id}`}>
                        📱 {im.name} (Cargar local)
                      </option>
                    ))}
                  </select>
                ) : (
                  <span className="flex max-w-[220px] items-center gap-1 truncate rounded-[var(--radius-sm)] bg-surface-raised px-2 py-1 text-[11px] font-medium text-text-secondary sm:max-w-none">
                    <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-success" />
                    <span className="truncate">{loadingModel ? "Cargando modelo..." : modelName}</span>
                  </span>
                )}
              </div>
            )}
          </div>
          <div className="flex shrink-0 items-center gap-1">
            <ChatParamsPanel params={chatParams} onChange={onChatParamsChange} />
          </div>
        </div>

        {/* Attachments preview */}
        {attachments.length > 0 && (
          <div className="mb-2 flex flex-wrap gap-1.5">
            {attachments.map((att) => (
              <div
                key={att.id}
                className="flex items-center gap-1.5 rounded-[var(--radius-md)] border border-paw-500/30 bg-surface-raised px-2 py-1 text-xs text-text-primary"
              >
                {att.kind === "image" ? (
                  <img src={att.content} alt={att.name} className="h-5 w-5 rounded object-cover" />
                ) : (
                  <FileText size={13} className="text-paw-400 shrink-0" />
                )}
                <span className="max-w-[140px] truncate">{att.name}</span>
                <button
                  type="button"
                  onClick={() => setAttachments((prev) => prev.filter((x) => x.id !== att.id))}
                  className="text-text-muted hover:text-danger"
                  title="Quitar adjunto"
                >
                  <X size={12} />
                </button>
              </div>
            ))}
          </div>
        )}

        {/* Input container */}
        <div className="relative rounded-[var(--radius-lg)] border border-border bg-surface-raised shadow-[var(--shadow-raised)] focus-within:border-paw-500/50 focus-within:ring-2 focus-within:ring-paw-500/15 interactive-hover">
          <input
            ref={fileInputRef}
            type="file"
            multiple
            accept=".txt,.md,.json,.csv,.log,.py,.rs,.ts,.tsx,.js,.jsx,.html,.css,.toml,.yaml,.yml,.xml,.sql,.sh,image/png,image/jpeg,image/webp,image/gif"
            onChange={handleFileChange}
            className="hidden"
          />
          <textarea
            ref={textareaRef}
            rows={1}
            value={value}
            onChange={(e) => onChange(e.target.value)}
            onKeyDown={handleKeyDown}
            disabled={disabled}
            placeholder="Message HiveBear..."
            className="block w-full resize-none bg-transparent px-3.5 py-2.5 pr-22 text-sm text-text-primary outline-none placeholder:text-text-muted disabled:cursor-not-allowed disabled:opacity-50 sm:px-4 sm:py-3 sm:pr-24"
          />

          {/* Attach + Send / Stop buttons */}
          <div className="absolute bottom-1.5 right-1.5 flex items-center gap-1 sm:bottom-2 sm:right-2">
            <button
              type="button"
              onClick={() => fileInputRef.current?.click()}
              disabled={disabled || streaming}
              className="interactive-hover press-scale flex h-8 w-8 items-center justify-center rounded-[var(--radius-md)] text-text-muted hover:bg-surface-overlay hover:text-paw-400 disabled:opacity-30"
              title="Adjuntar documento, código o imagen"
            >
              <Paperclip size={15} />
            </button>
            {streaming ? (
              <button
                onClick={onStop}
                className="interactive-hover press-scale flex h-8 w-8 items-center justify-center rounded-[var(--radius-md)] bg-surface-overlay text-text-secondary hover:bg-danger/20 hover:text-danger"
                title="Stop generating"
              >
                <Square size={14} fill="currentColor" />
              </button>
            ) : (
              <button
                onClick={triggerSend}
                disabled={(!value.trim() && attachments.length === 0) || disabled}
                className="interactive-hover press-scale flex h-8 w-8 items-center justify-center rounded-[var(--radius-md)] bg-paw-500 text-white hover:bg-paw-600 disabled:opacity-30 disabled:hover:bg-paw-500"
                title="Send (Enter)"
              >
                <Send size={14} />
              </button>
            )}
          </div>
        </div>

        {/* Keyboard hint */}
        <div className="mt-1.5 hidden text-center text-[10px] text-text-muted sm:block">
          <kbd className="rounded border border-border bg-surface-overlay px-1 py-0.5 font-mono text-[9px]">Enter</kbd>
          {" to send, "}
          <kbd className="rounded border border-border bg-surface-overlay px-1 py-0.5 font-mono text-[9px]">Shift+Enter</kbd>
          {" for new line"}
        </div>
      </div>
    </div>
  );
}
