import type { SectionId } from "./details-composition";

/** Scrolls the Details pane to a section below `root` and moves the focus there. */
export function showSection(root: Element | null | undefined, id: SectionId): void {
	const section = root?.querySelector<HTMLElement>(`[data-details-section="${id}"]`);
	if (!section) return;
	let pane = section.parentElement;
	while (pane && !/auto|scroll/.test(getComputedStyle(pane).overflowY)) pane = pane.parentElement;
	// Only the pane moves. `scrollIntoView` also shifts the clipped layout around it.
	if (pane) pane.scrollTop += section.getBoundingClientRect().top - pane.getBoundingClientRect().top;
	section.focus({ preventScroll: true });
}
