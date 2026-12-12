// A review can outlive a tab. Its start receives at most one host ID, even
// when the channel and the start response both report it.
export class ExecStart {
	#id: string | null = null;

	get id() {
		return this.#id;
	}

	assign(id: string) {
		this.#id ??= id;
	}
}

export function reviewedExecIds(
	hostIds: ReadonlySet<string>,
	tabs: readonly { startKey: ExecStart; id: string | null }[],
): Set<string> {
	const ids = new Set(hostIds);
	for (const tab of tabs) {
		const id = tab.id ?? tab.startKey.id;
		if (id) ids.add(id);
	}
	return ids;
}
