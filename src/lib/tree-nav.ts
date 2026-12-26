/**
 * Tree navigation types, section definitions, kind groupings, and helpers
 * for the IDE-style sidebar tree.
 */

import { isBuiltinKind, isClusterScopedKind } from "./kind-identity";
import type { DiscoveredResourceKind, ResourceKindSelection } from "./types";
import { CLUSTER_SCOPED_KINDS, SUPPORTED_KINDS } from "./types";

// ─── Tree Node Types ───────────────────────────────────────────────────────────

export type TreeNodeType =
  | "section"          // top-level section (Cluster Overview, Namespaces, etc.)
  | "namespace"        // namespace leaf node
  | "group"            // kind group (Workloads, Network, Config, Storage)
  | "kind";            // resource kind leaf node

export interface TreeNodeId {
  type: TreeNodeType;
  section: string;           // section name
  namespace?: string;        // namespace name (for namespace/group/kind nodes)
  group?: string;            // group name (for kind nodes)
  kind?: string;             // kind name (for kind nodes)
  resourceKind?: DiscoveredResourceKind;
}

/** A node in the sidebar tree. */
export interface TreeNode {
  id: TreeNodeId;
  label: string;
  description?: string;
  disabled?: boolean;
  selectable?: boolean;
  children?: TreeNode[];
}

// ─── Kind Groupings ────────────────────────────────────────────────────────────

export const KIND_GROUPS = {
  Workloads: ["Pod", "Deployment", "ReplicaSet", "StatefulSet", "DaemonSet", "Job", "CronJob", "HorizontalPodAutoscaler", "PodDisruptionBudget"] as const,
  Network: ["Service", "Ingress", "NetworkPolicy"] as const,
  Config: ["ConfigMap", "Secret", "ResourceQuota"] as const,
  Storage: ["PersistentVolumeClaim", "PersistentVolume", "StorageClass"] as const,
} as const;

export type KindGroupName = keyof typeof KIND_GROUPS;

// ─── Section Definitions ───────────────────────────────────────────────────────

// SAFETY: readonly assertions preserve literal section configuration while empty child lists
// intentionally share the same readonly string contract as populated lists.
export const SECTIONS = {
  /** Workspace Overview: saved workspace scope, shortcuts, and status summary. */
  workspaceOverview: {
    id: "workspaceOverview",
    label: "Workspace Overview",
    // SAFETY: empty section has same readonly child-name contract as populated sections.
    children: [] as readonly string[],
  },
  /** Fleet: the workspace's contexts compared. */
  fleet: {
    id: "fleet",
    label: "Fleet",
    // SAFETY: the fleet page has no static child-name navigation entries.
    children: [] as readonly string[],
  },
  /** Cluster Overview: cluster-scoped resources (Node, StorageClass, PersistentVolume) */
  clusterOverview: {
    id: "clusterOverview",
    label: "Cluster Overview",
    children: ["Node", "StorageClass", "PersistentVolume"] as const,
  },
  /** Namespaces: per-namespace browsing */
  namespaces: {
    id: "namespaces",
    label: "Namespaces",
    // SAFETY: namespaces are populated dynamically, so static child-name list is empty.
    children: [] as readonly string[], // populated dynamically
  },
  /** Workloads: Pod, Deployment, ReplicaSet, StatefulSet, DaemonSet, Job, CronJob, HorizontalPodAutoscaler, PodDisruptionBudget */
  workloads: {
    id: "workloads",
    label: "Workloads",
    children: [...KIND_GROUPS.Workloads] as const,
  },
  /** Network: Service, Ingress, NetworkPolicy */
  network: {
    id: "network",
    label: "Network",
    children: [...KIND_GROUPS.Network] as const,
  },
  /** Config: ConfigMap, Secret, ResourceQuota */
  config: {
    id: "config",
    label: "Config",
    children: [...KIND_GROUPS.Config] as const,
  },
  /** Storage: PersistentVolumeClaim, PersistentVolume, StorageClass */
  storage: {
    id: "storage",
    label: "Storage",
    children: [...KIND_GROUPS.Storage] as const,
  },
  /** Custom Resources: read-only inventory of CRD-backed API resources. */
  discovered: {
    id: "discovered",
    label: "Custom Resources",
    // SAFETY: custom resource kinds come from discovery rather than static child names.
    children: [] as readonly string[],
  },
  /** GitOps: Argo CD and Flux provider resources. */
  argo: {
    id: "argo",
    label: "GitOps",
    children: [
      "Argo CD Applications",
      "Argo CD ApplicationSets",
      "Argo CD AppProjects",
      "Flux Git Repositories",
      "Flux OCI Repositories",
      "Flux Helm Repositories",
      "Flux Helm Charts",
      "Flux Buckets",
      "Flux Kustomizations",
      "Flux Helm Releases",
      "Flux Providers",
      "Flux Alerts",
      "Flux Receivers",
      "Flux Image Repositories",
      "Flux Image Policies",
      "Flux Image Update Automations",
      "Definitions",
      "Administration",
    ] as const,
  },
  /** Helm: read-only release inventory from Helm v3 storage objects. */
  helm: {
    id: "helm",
    label: "Helm",
    children: ["Releases"] as const,
  },
  /** Manifests: local manifest projects and Kustomize overlays. */
  manifests: {
    id: "manifests",
    label: "Manifests",
    // SAFETY: the manifests page has no static child-name navigation entries.
    children: [] as readonly string[],
  },
  /** Incidents: workspace-level triage across resource status and warning events. */
  incidents: {
    id: "incidents",
    label: "Incidents",
    // SAFETY: incident surface has no static child-name navigation entries.
    children: [] as readonly string[],
  },
  /** Port Forwards: workspace-level live tunnel management. */
  portForwards: {
    id: "portForwards",
    label: "Port Forwards",
    // SAFETY: port-forward surface has no static child-name navigation entries.
    children: [] as readonly string[],
  },
  /** RBAC: read-only security inspection across namespaced and cluster-scoped RBAC. */
  rbac: {
    id: "rbac",
    label: "RBAC",
    children: ["Namespace Access", "Roles", "Cluster Roles", "Bindings", "Service Accounts"] as const,
  },
} as const;

export type SectionName = keyof typeof SECTIONS;

// ─── Static Sections (always present, no namespace required) ──────────────────

/** Sections that are always shown regardless of namespace selection. */
export const STATIC_SECTION_NAMES: SectionName[] = [
  "workspaceOverview",
  "fleet",
  "clusterOverview",
  "workloads",
  "network",
  "config",
  "storage",
  "discovered",
  "argo",
  "helm",
  "manifests",
  "incidents",
  "portForwards",
  "rbac",
];

// ─── TreeNodeId Helpers ────────────────────────────────────────────────────────

export function nodeIdToString(id: TreeNodeId): string {
  const parts = [id.type, id.section];
  if (id.namespace) parts.push(id.namespace);
  if (id.group) parts.push(id.group);
  if (id.kind) parts.push(id.kind);
  return parts.join("::");
}

export function isSectionName(value: string): value is SectionName {
  return Object.hasOwn(SECTIONS, value);
}

function isKindGroupName(value: string | undefined): value is KindGroupName {
  return value !== undefined && Object.hasOwn(KIND_GROUPS, value);
}

export function makeNamespaceNode(namespace: string): TreeNode {
  return {
    id: { type: "namespace", section: "namespaces", namespace },
    label: namespace,
  };
}

// ─── Scope Resolution ───────────────────────────────────────────────────────────

export interface TreeScope {
  /** The selected section name (or null if root/cluster overview) */
  section: SectionName | "clusterOverview" | null;
  /** The selected namespace (null = cluster overview / no namespace selected) */
  namespace: string | null;
  /** The selected kind group (null if not in a group) */
  group: string | null;
  /** The selected resource kind(s) */
  kinds: ResourceKindSelection[];
  /** Whether the scope is for cluster-scoped resources */
  clusterScoped: boolean;
  /** Whether the scope is for the GitOps section */
  argoMode: boolean;
  /** Whether the scope is for Helm */
  helmMode: boolean;
  /** Whether the scope is for incident triage */
  incidentMode: boolean;
  /** Whether the scope is for workspace port-forward management */
  portForwardMode: boolean;
  /** Whether the scope is for RBAC inspection */
  rbacMode: boolean;
}

function emptyTreeScope(): TreeScope {
  return { section: null, namespace: null, group: null, kinds: [], clusterScoped: false, argoMode: false, helmMode: false, incidentMode: false, portForwardMode: false, rbacMode: false };
}

/**
 * Given a selected tree node, compute the full scope needed to drive ResourceList.
 * Returns kinds based on selection depth: section → group → kind.
 */
export function resolveTreeScope(nodeId: TreeNodeId | null): TreeScope {
  if (!nodeId) {
    return emptyTreeScope();
  }

  if (nodeId.type === "section") {
    if (nodeId.section === "clusterOverview") {
      return {
        section: "clusterOverview",
        namespace: null,
        group: null,
        kinds: [...CLUSTER_SCOPED_KINDS],
        clusterScoped: true,
        argoMode: false,
        helmMode: false,
        incidentMode: false,
        portForwardMode: false,
        rbacMode: false,
      };
    }
    if (nodeId.section === "namespaces") {
      const namespacedKinds = SUPPORTED_KINDS.filter((kind) => !isClusterScopedKind(kind));
      return {
        section: "namespaces",
        namespace: null,
        group: null,
        kinds: namespacedKinds,
        clusterScoped: false,
        argoMode: false,
        helmMode: false,
        incidentMode: false,
        portForwardMode: false,
        rbacMode: false,
      };
    }
    // Section selected without namespace — no kinds yet
    if (!isSectionName(nodeId.section)) {
      return emptyTreeScope();
    }
    // An "All namespaces" category, such as Network, selects its kinds in every workspace namespace.
    const category = SECTIONS[nodeId.section].label;
    if (isKindGroupName(category)) {
      return {
        section: nodeId.section,
        namespace: null,
        group: category,
        kinds: [...KIND_GROUPS[category]],
        clusterScoped: false,
        argoMode: false,
        helmMode: false,
        incidentMode: false,
        portForwardMode: false,
        rbacMode: false,
      };
    }
    return {
      section: nodeId.section,
      namespace: null,
      group: null,
      kinds: [],
      clusterScoped: false,
      argoMode: nodeId.section === "argo",
      helmMode: nodeId.section === "helm",
      incidentMode: nodeId.section === "incidents",
      portForwardMode: nodeId.section === "portForwards",
      rbacMode: nodeId.section === "rbac",
    };
  }

  if (nodeId.type === "namespace") {
    // Namespace selected — return all namespaced kinds for that namespace
    const namespacedKinds = SUPPORTED_KINDS.filter((kind) => !isClusterScopedKind(kind));
    return {
      section: "namespaces",
      namespace: nodeId.namespace ?? null,
      group: null,
      kinds: namespacedKinds,
      clusterScoped: false,
      argoMode: false,
      helmMode: false,
      incidentMode: false,
      portForwardMode: false,
      rbacMode: false,
    };
  }

  if (nodeId.type === "group") {
    if (!isKindGroupName(nodeId.group) || !isSectionName(nodeId.section)) {
      return emptyTreeScope();
    }
    const groupName = nodeId.group;
    const groupKinds = KIND_GROUPS[groupName];
    const kinds: ResourceKindSelection[] = [...groupKinds];
    return {
      section: nodeId.section,
      namespace: nodeId.namespace ?? null,
      group: groupName,
      kinds,
      clusterScoped: false,
      argoMode: false,
      helmMode: false,
      incidentMode: false,
      portForwardMode: false,
      rbacMode: false,
    };
  }

  if (nodeId.type === "kind") {
    if (!isSectionName(nodeId.section)) {
      return emptyTreeScope();
    }
    return {
      section: nodeId.section,
      namespace: nodeId.namespace ?? null,
      group: nodeId.group ?? null,
      kinds: nodeId.resourceKind
        ? [nodeId.resourceKind]
        : nodeId.kind && isBuiltinKind(nodeId.kind)
          ? [nodeId.kind]
          : [],
      clusterScoped: nodeId.resourceKind
        ? !nodeId.resourceKind.namespaced
        : nodeId.kind
          ? isClusterScopedKind(nodeId.kind)
          : false,
      argoMode: nodeId.section === "argo",
      helmMode: nodeId.section === "helm",
      incidentMode: nodeId.section === "incidents",
      portForwardMode: nodeId.section === "portForwards",
      rbacMode: nodeId.section === "rbac",
    };
  }

  return emptyTreeScope();
}
