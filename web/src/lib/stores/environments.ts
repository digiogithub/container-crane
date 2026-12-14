import type {
  Endpoint,
  EndpointSnapshot,
  Environment,
  EnvironmentKind,
} from "#lib/api/types.ts";

export const SELECTED_ENV_KEY = "crane.environment";

export type EnvFamily = "docker" | "kubernetes" | "other";

export function envFamily(kind: EnvironmentKind): EnvFamily {
  if (kind.startsWith("kubernetes")) return "kubernetes";
  if (kind.startsWith("docker") || kind === "agent" || kind === "edge_agent")
    return "docker";
  return "other";
}

export const KIND_LABELS: Record<string, string> = {
  docker: "Docker",
  docker_agent: "Docker (agent)",
  docker_edge_agent: "Docker (edge agent)",
  kubernetes_edge_agent: "Kubernetes (edge agent)",
  kubernetes_local: "Kubernetes (in-cluster)",
  kubernetes_kubeconfig: "Kubernetes (kubeconfig)",
};

export function kindLabel(kind: EnvironmentKind): string {
  return KIND_LABELS[kind] ?? kind.replaceAll("_", " ");
}

/** Keeps the current selection when it still exists, else the first environment (or none). */
export function pickSelected(
  list: readonly Pick<Environment, "id">[],
  current: number | null,
): number | null {
  if (current != null && list.some((e) => e.id === current)) return current;
  return list[0]?.id ?? null;
}

export function latestSnapshot(
  endpoint: Endpoint | undefined,
): EndpointSnapshot | undefined {
  const snaps = endpoint?.Snapshots ?? endpoint?.Kubernetes?.Snapshots ?? [];
  return snaps.at(-1) ?? undefined;
}

export type EnvStatus = "up" | "down" | "unknown";

export function envStatus(endpoint: Endpoint | undefined): EnvStatus {
  if (!endpoint) return "unknown";
  return endpoint.Status === 1
    ? "up"
    : endpoint.Status === 2
      ? "down"
      : "unknown";
}

export function readSelected(
  storage: Pick<Storage, "getItem"> | undefined,
): number | null {
  try {
    const raw = storage?.getItem(SELECTED_ENV_KEY);
    const n = raw == null ? NaN : Number(raw);
    return Number.isInteger(n) ? n : null;
  } catch {
    return null;
  }
}
