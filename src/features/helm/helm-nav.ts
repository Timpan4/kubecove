import type { TreeNodeId } from "@/lib/tree-nav";

/** A task of the Helm page. It has no sidebar row, so the Helm row stays selected. */
export const INSTALL_CHART_LABEL = "Install chart";
export const INSTALL_CHART_NODE: TreeNodeId = { type: "kind", section: "helm", kind: INSTALL_CHART_LABEL };
