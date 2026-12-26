/** One read at a time. An answer that a newer read or a reset replaced is dropped. */
export class LatestRead<T> {
	value = $state.raw<T | null>(null);
	error = $state.raw<unknown>(null);
	pending = $state(false);
	private current = 0;

	/** `keep` leaves the old value up until the answer is there. */
	async run(read: () => Promise<T>, keep = false) {
		this.current += 1;
		const mine = this.current;
		this.pending = true;
		this.error = null;
		if (!keep) this.value = null;
		try {
			const value = await read();
			if (mine === this.current) this.value = value;
		} catch (cause) {
			if (mine !== this.current) return;
			this.value = null;
			this.error = cause;
		} finally {
			if (mine === this.current) this.pending = false;
		}
	}

	reset() {
		this.current += 1;
		this.value = null;
		this.error = null;
		this.pending = false;
	}
}
