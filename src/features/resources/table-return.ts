/** Where the table was when a row's details opened, so closing them can go back there. */
export interface TableReturn {
	key: string;
	page: number;
	scrollTop: number;
}

/** Remembers the row to go back to when its details close. */
export function tableReturns() {
	let target: TableReturn | null = null;
	/** The row that was clicked. Unsaved changes can keep the open details in place. */
	let opening: TableReturn | null = null;
	return {
		/**
		 * A row was clicked. Opening another row of the same page while details
		 * show keeps the first scroll position, because the open panel changes
		 * the table's size.
		 */
		open(row: TableReturn, detailOpen: boolean) {
			const kept = detailOpen && target?.page === row.page ? target : row;
			opening = { ...row, scrollTop: kept.scrollTop };
		},
		/** Details show for `key`. A row whose opening was cancelled never becomes the one to go back to. */
		shown(key: string) {
			if (opening?.key !== key) return;
			target = opening;
			opening = null;
		},
		/** The details closed. Nothing of this visit is left for the next one. */
		closed(): TableReturn | null {
			const closed = target;
			target = opening = null;
			return closed;
		},
	};
}

/** Focus goes back to the row only when closing the details left it nowhere. */
export function focusWasLost(active: Element | null): boolean {
	return active === null || active === document.body;
}
