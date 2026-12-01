import { useEffect, useState } from "react";
import { useProfile, useRecommendations } from "../hooks/useProfile";
import { useLoadedModels, useModelLoader } from "../hooks/useInference";
import { useInstalledModels, useModelInstall } from "../hooks/useRegistry";
import { getKarmaStatus, getKarmaDevices, type KarmaStatus, type KarmaDevicesReport } from "../lib/invoke";
import ResourceGauge from "../components/ResourceGauge";
import MeshStatusPill from "../components/MeshStatusPill";
import { Card, Button, Badge, Surface, EmptyState } from "../components/ui";
import { formatBytes, formatToksPerSec } from "../types";
import {
  Cpu, HardDrive, MemoryStick, Monitor, Download, MessageSquare,
  Loader, Zap, Users, ArrowRight,
} from "lucide-react";
import { useNavigate } from "react-router-dom";

export default function Dashboard() {
  const { profile, loading: profileLoading } = useProfile();
  const { recommendations, loading: recsLoading } = useRecommendations();
  const { models: loadedModels } = useLoadedModels();
  const { models: installedModels, refresh: refreshInstalled } = useInstalledModels();
  const { loading: modelLoading, load } = useModelLoader();
  const { installing, install } = useModelInstall();
  const [karmaStatus, setKarmaStatus] = useState<KarmaStatus | null>(null);
  const [karmaReport, setKarmaReport] = useState<KarmaDevicesReport | null>(null);
  const navigate = useNavigate();

  useEffect(() => {
    let active = true;
    const loadKarma = async () => {
      try {
        const [ks, kr] = await Promise.all([getKarmaStatus(), getKarmaDevices()]);
        if (active) {
          setKarmaStatus(ks);
          setKarmaReport(kr);
        }
      } catch {
        // ignore transient offline error
      }
    };
    loadKarma();
    const timer = setInterval(loadKarma, 20_000);
    return () => {
      active = false;
      clearInterval(timer);
    };
  }, []);

  const hasModels = installedModels.length > 0;
  const hasLoaded = loadedModels.length > 0;
  const topRec = recommendations[0] ?? null;

  const handleInstallTop = async () => {
    if (!topRec || installing) return;
    const result = await install(topRec.model_id, topRec.quantization);
    if (result) refreshInstalled();
  };

  const handleLoadAndChat = async (modelId: string) => {
    const result = await load(modelId);
    if (result) navigate("/chat");
  };

  if (profileLoading) {
    return (
      <Surface>
        <EmptyState
          icon={<Loader size={24} className="animate-spin text-paw-500" />}
          title="Sniffing your hardware..."
          description="Profiling CPU, memory, GPU, and storage."
        />
      </Surface>
    );
  }

  if (!profile) {
    return (
      <Surface>
        <div className="text-danger text-sm">Failed to detect hardware.</div>
      </Surface>
    );
  }

  return (
    <Surface>
      <div className="space-y-6">
        {/* ── Header ─────────────────────────────────────────────────────── */}
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <h1 className="text-base font-semibold text-text-primary">HiveBear Dashboard</h1>
            <p className="text-[11px] text-text-muted">Descentralizado & Mantenido por @kuromi04</p>
          </div>
          <MeshStatusPill />
        </div>

        {/* ── Quick Karma & P2P Swarm Bar ──────────────────────────────── */}
        <Card padding="sm" className="bg-surface-overlay/60 border-border/80">
          <div className="flex flex-wrap items-center justify-between gap-4">
            <div className="flex items-center gap-3">
              <div className="flex h-9 w-9 items-center justify-center rounded-[var(--radius-md)] bg-paw-500/10 text-paw-500 font-bold text-sm">
                ⚖️
              </div>
              <div>
                <div className="flex flex-wrap items-center gap-2">
                  <span className="text-xs font-semibold text-text-primary">
                    Karma: +{karmaStatus?.karma ?? 0} pts
                  </span>
                  <Badge
                    variant={
                      karmaStatus?.tier === "VIP_ALPHA"
                        ? "accent"
                        : karmaStatus?.tier === "CONTRIBUTOR"
                          ? "success"
                          : "default"
                    }
                  >
                    {karmaStatus?.tier === "VIP_ALPHA"
                      ? "VIP_ALPHA (Prioridad Máxima)"
                      : karmaStatus?.tier === "CONTRIBUTOR"
                        ? "CONTRIBUTOR"
                        : "COMMUNITY"}
                  </Badge>
                </div>
                <p className="text-[11px] text-text-muted">
                  {karmaStatus?.next_tier_at != null
                    ? `Te faltan ${Math.max(0, karmaStatus.next_tier_at - karmaStatus.karma)} pts para el siguiente nivel. LAN local siempre es gratis.`
                    : "Nivel máximo alcanzado: tus peticiones tienen prioridad absoluta en la red Mesh."}
                </p>
              </div>
            </div>
            <div className="flex items-center gap-2">
              <Button size="sm" variant="secondary" onClick={() => navigate("/mesh")}>
                Ver Nodos y Ranking
              </Button>
            </div>
          </div>

          {/* Per-Device Karma Breakdown directly on Dashboard */}
          {karmaReport && karmaReport.devices.length > 0 && (
            <div className="mt-3 border-t border-border/70 pt-3">
              <div className="mb-2 flex flex-wrap items-center justify-between gap-2 text-[11px] text-text-muted">
                <span className="font-semibold uppercase tracking-wide text-text-secondary">
                  📊 Karma por Dispositivo ({karmaReport.devices.length})
                </span>
                <span>
                  Red total: <strong className="text-success">+{karmaReport.total_karma_circulating} Karma</strong> ·{" "}
                  {karmaReport.total_tokens_served.toLocaleString()} tokens servidos
                </span>
              </div>
              <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                {karmaReport.devices.slice(0, 4).map((dev) => (
                  <div
                    key={dev.node_id}
                    className={`flex items-center justify-between gap-2 rounded-[var(--radius-md)] border px-3 py-2 text-xs ${
                      dev.is_self
                        ? "border-paw-500/40 bg-paw-500/5"
                        : "border-border bg-surface/80"
                    }`}
                  >
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-1.5">
                        <span>{dev.is_mobile ? "📱" : "🖥️"}</span>
                        <span className="truncate font-medium text-text-primary">
                          {dev.device_name}
                        </span>
                        {dev.is_self && (
                          <span className="shrink-0 rounded bg-paw-500/20 px-1.5 py-0.5 text-[10px] font-semibold text-paw-400">
                            Este equipo
                          </span>
                        )}
                      </div>
                      <p className="mt-0.5 truncate text-[10px] text-text-muted">
                        <span className={dev.online ? "text-success" : "text-text-muted"}>
                          {dev.online ? "● En línea" : "○ Guardado"}
                        </span>
                        {" · "}
                        {dev.serving_model_id ? `Modelo: ${dev.serving_model_id}` : `ID ${dev.node_id.slice(0, 8)}…`}
                        {dev.tokens_served > 0 && ` · ${dev.tokens_served.toLocaleString()} tok servidos`}
                        {dev.tokens_consumed > 0 && ` · ${dev.tokens_consumed.toLocaleString()} tok usados`}
                      </p>
                    </div>
                    <div className="shrink-0 text-right">
                      <span className="block font-mono text-sm font-bold text-success">
                        +{dev.karma} pts
                      </span>
                      <span className="block text-[10px] text-text-muted">{dev.karma_tier}</span>
                    </div>
                  </div>
                ))}
              </div>
            </div>
          )}
        </Card>

        {/* ── Zone 1: Hero / Status ─────────────────────────────────────── */}

        {!hasModels && !recsLoading && topRec ? (
          /* First-run: no models installed */
          <Card padding="lg" className="border-paw-500/20 bg-gradient-to-br from-paw-500/5 to-paw-600/10">
            <div className="flex items-start gap-4">
              <div className="flex h-12 w-12 shrink-0 items-center justify-center rounded-[var(--radius-lg)] bg-paw-500/10">
                <Zap size={24} className="text-paw-500" />
              </div>
              <div className="flex-1">
                <h2 className="text-lg font-semibold">Get Started</h2>
                <p className="mt-1 text-sm text-text-secondary">
                  HiveBear analyzed your hardware and found the perfect model.
                  One click to install and start chatting.
                </p>
                <div className="mt-4 flex items-center gap-4">
                  <Button onClick={handleInstallTop} disabled={!!installing}>
                    {installing ? <Loader size={16} className="animate-spin" /> : <Download size={16} />}
                    Install {topRec.model_name} ({topRec.quantization})
                  </Button>
                  <span className="text-xs text-text-muted">
                    {formatBytes(topRec.estimated_memory_usage_bytes)} ·{" "}
                    {formatToksPerSec(topRec.estimated_tokens_per_sec)}
                  </span>
                </div>
              </div>
            </div>
          </Card>
        ) : hasLoaded ? (
          /* Model is loaded and ready */
          <Card padding="lg" className="border-paw-500/20">
            <div className="flex items-center justify-between">
              <div className="flex items-center gap-3">
                <div className="flex h-10 w-10 items-center justify-center rounded-[var(--radius-lg)] bg-success/10">
                  <span className="h-2.5 w-2.5 rounded-full bg-success animate-pulse" />
                </div>
                <div>
                  <div className="flex items-center gap-2">
                    <span className="text-sm font-semibold">
                      {loadedModels[0].model_path.split("/").pop()}
                    </span>
                    <Badge variant="default">{loadedModels[0].engine}</Badge>
                  </div>
                  <p className="text-xs text-text-muted">
                    Ready · ctx {loadedModels[0].context_length.toLocaleString()}
                    {loadedModels[0].gpu_layers != null && ` · ${loadedModels[0].gpu_layers} GPU layers`}
                  </p>
                </div>
              </div>
              <Button onClick={() => navigate("/chat")}>
                <MessageSquare size={14} />
                Open Chat
                <ArrowRight size={14} />
              </Button>
            </div>

            {/* Additional loaded models */}
            {loadedModels.length > 1 && (
              <div className="mt-3 flex flex-wrap gap-2 border-t border-border pt-3">
                {loadedModels.slice(1).map((m) => (
                  <Badge key={m.handle_id} variant="accent">
                    <span className="h-1.5 w-1.5 rounded-full bg-success" />
                    {m.model_path.split("/").pop()}
                  </Badge>
                ))}
              </div>
            )}
          </Card>
        ) : hasModels ? (
          /* Models installed but none loaded */
          <Card padding="lg" className="border-paw-500/15 bg-paw-500/[0.03]">
            <div className="flex items-center gap-3">
              <MessageSquare size={20} className="text-paw-500" />
              <div className="flex-1">
                <p className="text-sm font-medium">Ready to chat</p>
                <p className="text-xs text-text-secondary">
                  {installedModels.length} model{installedModels.length > 1 ? "s" : ""} installed. Load one to start.
                </p>
              </div>
            </div>
            <div className="mt-3 flex flex-wrap gap-2">
              {installedModels.slice(0, 3).map((m) => (
                <Button
                  key={m.id}
                  variant="secondary"
                  size="sm"
                  onClick={() => handleLoadAndChat(m.id)}
                  disabled={modelLoading}
                >
                  {modelLoading ? <Loader size={12} className="animate-spin" /> : <Zap size={12} />}
                  {m.name}
                </Button>
              ))}
            </div>
          </Card>
        ) : null}

        {/* ── Zone 2: System (bento grid) ──────────────────────────────── */}

        <div className="grid grid-cols-1 gap-4 sm:grid-cols-5">
          {/* Left: Resource gauges */}
          <div className="space-y-4 sm:col-span-3">
            <ResourceGauge
              label="Memory Usage"
              used={profile.memory.total_bytes - profile.memory.available_bytes}
              total={profile.memory.total_bytes}
              unit=""
            />
            {profile.gpus.length > 0 && (
              <ResourceGauge
                label="GPU VRAM"
                used={0}
                total={profile.gpus[0].vram_bytes}
                unit=""
              />
            )}
          </div>

          {/* Right: Hardware summary */}
          <Card className="sm:col-span-2">
            <h3 className="mb-3 text-xs font-semibold uppercase tracking-wider text-text-muted">Hardware</h3>
            <div className="space-y-3">
              <HardwareRow icon={<Cpu size={14} />} label="CPU" value={profile.cpu.model_name} detail={`${profile.cpu.physical_cores}c / ${profile.cpu.logical_cores}t`} />
              <HardwareRow icon={<MemoryStick size={14} />} label="RAM" value={formatBytes(profile.memory.total_bytes)} detail={`${profile.memory.estimated_bandwidth_gbps.toFixed(1)} GB/s`} />
              {profile.gpus.length > 0 ? (
                <HardwareRow icon={<Monitor size={14} />} label="GPU" value={profile.gpus[0].name} detail={`${formatBytes(profile.gpus[0].vram_bytes)} · ${profile.gpus[0].compute_api}`} />
              ) : (
                <HardwareRow icon={<Monitor size={14} />} label="GPU" value="None detected" detail="CPU-only inference" />
              )}
              <HardwareRow icon={<HardDrive size={14} />} label="Storage" value={`${formatBytes(profile.storage.available_bytes)} free`} detail={`${profile.storage.estimated_read_speed_mbps.toFixed(0)} MB/s read`} />
            </div>
          </Card>
        </div>

        {/* ── Zone 3: Discovery ────────────────────────────────────────── */}

        <section>
          <h2 className="mb-3 text-sm font-semibold text-text-secondary">Recommended for This Device</h2>
          {recsLoading ? (
            <p className="text-xs text-text-muted">Calculating...</p>
          ) : recommendations.length === 0 ? (
            <p className="text-xs text-text-muted">No models found for this hardware profile.</p>
          ) : (
            <div className="space-y-2">
              {recommendations.slice(0, 3).map((rec) => (
                <Card
                  key={`${rec.model_id}-${rec.quantization}`}
                  interactive
                  padding="sm"
                  className="group"
                  onClick={() => navigate("/models")}
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex items-center gap-2">
                      <span className="text-sm font-medium">{rec.model_name}</span>
                      <Badge variant="default">{rec.quantization}</Badge>
                    </div>
                    <div className="flex items-center gap-3 text-xs">
                      <span className="text-text-secondary">
                        {formatBytes(rec.estimated_memory_usage_bytes)}
                      </span>
                      <span className={
                        rec.estimated_tokens_per_sec >= 20 ? "text-success"
                          : rec.estimated_tokens_per_sec >= 10 ? "text-warning"
                          : "text-danger"
                      }>
                        {formatToksPerSec(rec.estimated_tokens_per_sec)}
                      </span>
                      <span className="font-mono text-text-muted">
                        {(rec.confidence * 100).toFixed(0)}%
                      </span>
                    </div>
                  </div>
                </Card>
              ))}
            </div>
          )}
        </section>

        {/* Mesh callout */}
        {hasModels && (
          <Card padding="sm" interactive onClick={() => navigate("/mesh")} className="group">
            <div className="flex items-center gap-3">
              <Users size={14} className="shrink-0 text-paw-500" />
              <p className="flex-1 text-xs text-text-secondary">
                Share your idle compute with the hive. Help other bears run AI on devices that can't do it alone.
              </p>
              <ArrowRight size={12} className="text-text-muted opacity-0 group-hover:opacity-100 interactive-hover" />
            </div>
          </Card>
        )}
      </div>
    </Surface>
  );
}

function HardwareRow({ icon, label, value, detail }: {
  icon: React.ReactNode; label: string; value: string; detail: string;
}) {
  return (
    <div className="flex items-start gap-2.5">
      <div className="mt-0.5 text-text-muted">{icon}</div>
      <div className="min-w-0 flex-1">
        <div className="flex items-baseline justify-between gap-2">
          <span className="text-[11px] uppercase tracking-wider text-text-muted">{label}</span>
        </div>
        <p className="truncate text-xs font-medium text-text-primary">{value}</p>
        <p className="truncate text-[11px] text-text-muted">{detail}</p>
      </div>
    </div>
  );
}
