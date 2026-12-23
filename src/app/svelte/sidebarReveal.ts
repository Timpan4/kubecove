/** Whether a branch of the tree around `row` still folds, which can move the row. */
function treeFolds(row: Element): boolean {
	const branches = row.closest("nav")?.querySelectorAll<HTMLElement>("[data-slot='sidebar-branch']") ?? [];
	// Svelte makes a branch inert as its slide starts. The slide's animation exists before that.
	return [...branches].some((branch) => branch.inert || branch.getAnimations().length > 0);
}

/**
 * Scrolls `row` into view and holds it there until the tree's folds have settled, then calls
 * `done`, at once if none runs. Returns a function that gives the row up before that.
 */
export function keepInView(row: Element, done: () => void): () => void {
	let frame = 0;
	const follow = () => {
		row.scrollIntoView({ block: "nearest" });
		if (treeFolds(row)) frame = requestAnimationFrame(follow);
		else done();
	};
	follow();
	return () => cancelAnimationFrame(frame);
}
