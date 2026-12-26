import { noPayload, oneOf, type StepParsers, string } from "./contract-values";

const AREAS = ["Fleet", "Manifests", "Definitions", "Administration", "Install chart"] as const;
export type Area = (typeof AREAS)[number];
const area = (item: { area?: unknown }) => ({ area: oneOf(AREAS, item.area, "a navigation area") });

export const navigationAreasSteps = {
	/** Opens the area through its sidebar row, or through the Helm page's button for Install chart. */
	openArea: area,
	openAreaFromPalette: area,
	/** The page shows its heading, and its sidebar row is selected. Install chart keeps Helm selected. */
	expectArea: area,
	/** Leaves a page inside GitOps from the keyboard. The focus returns to the sidebar row or the button that opened it. */
	backToGitOps: (item) => ({
		page: oneOf(["All deliveries", "Definitions", "Administration"] as const, item.page, "a page inside GitOps"),
		opener: oneOf(["row", "button"] as const, item.opener, "what opened the page"),
	}),
	expectDetailArea: (item) => ({ section: string(item.section) }),
	expectHelmReleaseOperations: noPayload,
	/** Opens the explanation from the denied details read. */
	openAccessExplanation: noPayload,
	expectAccessExplanation: noPayload,
} satisfies StepParsers;
