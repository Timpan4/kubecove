type Compare = (left: string, right: string) => number;

/** One integer per value, in the order of the values. Equal values share a rank. */
export interface Ranks {
	ranks: Uint32Array;
	/** Ranks run from 0 to `count` - 1. */
	count: number;
	/** Some values share a rank although they differ, such as "a" and "A" under a base-letter collator. */
	merged: boolean;
}

/**
 * A key whose code-unit order is close to a numeric collator's order for
 * Kubernetes names: letters fold to lower case and a digit run starts with its
 * length. As a guess it can be wrong.
 */
export function numericGuess(value: string): string {
	let key = "";
	let copied = 0;
	for (let index = 0; index < value.length; index++) {
		const code = value.charCodeAt(index);
		if (code < 48 || code > 57) continue;
		let end = index + 1;
		while (end < value.length && value.charCodeAt(end) >= 48 && value.charCodeAt(end) <= 57) end++;
		key += value.slice(copied, index) + String.fromCharCode(48 + Math.min(end - index, 48));
		copied = index;
		index = end;
	}
	return (key + value.slice(copied)).toLowerCase();
}

/**
 * Ranks values as `compare` orders them.
 *
 * Collator calls dominate a large sort. Sorting the distinct values by a cheap
 * `guess` key first lets one collator call per neighbouring pair confirm the
 * order. When a pair is wrong, as in a locale that orders letters differently,
 * the collator sorts the values itself, so the order is exact in every locale.
 */
export function collationRanks(values: readonly string[], compare: Compare, guess?: (value: string) => string): Ranks {
	const ids = new Uint32Array(values.length);
	const idByValue = new Map<string, number>();
	const distinct: { value: string; key: string; id: number }[] = [];
	for (let index = 0; index < values.length; index++) {
		const value = values[index];
		let id = idByValue.get(value);
		if (id === undefined) {
			id = distinct.length;
			idByValue.set(value, id);
			distinct.push({ value, key: guess ? guess(value) : value, id });
		}
		ids[index] = id;
	}
	distinct.sort((left, right) => (left.key < right.key ? -1 : left.key > right.key ? 1 : 0));

	const rankById = new Uint32Array(distinct.length);
	const assign = () => {
		let rank = 0;
		for (let index = 1; index < distinct.length; index++) {
			const order = compare(distinct[index - 1].value, distinct[index].value);
			if (order > 0) return -1;
			if (order < 0) rank++;
			rankById[distinct[index].id] = rank;
		}
		if (distinct.length) rankById[distinct[0].id] = 0;
		return distinct.length ? rank + 1 : 0;
	};
	let count = assign();
	if (count < 0) {
		distinct.sort((left, right) => compare(left.value, right.value));
		count = assign();
	}
	for (let index = 0; index < ids.length; index++) ids[index] = rankById[ids[index]];
	return { ranks: ids, count, merged: count < distinct.length };
}

/** Ranks finite numbers in ascending order. */
export function numberRanks(values: Float64Array): Ranks {
	const rankByValue = new Map<number, number>();
	for (const value of values) rankByValue.set(value, 0);
	const distinct = Float64Array.from(rankByValue.keys()).sort();
	for (let rank = 0; rank < distinct.length; rank++) rankByValue.set(distinct[rank], rank);
	const ranks = new Uint32Array(values.length);
	for (let index = 0; index < values.length; index++) ranks[index] = rankByValue.get(values[index]) ?? 0;
	return { ranks, count: distinct.length, merged: false };
}

/** Reorders `order`, a list of indexes, by rank in linear time. Indexes of equal rank keep their order. */
export function orderByRank(
	order: Uint32Array<ArrayBuffer>,
	{ ranks, count }: { ranks: ArrayLike<number>; count: number },
	desc = false,
): Uint32Array<ArrayBuffer> {
	const starts = new Uint32Array(count + 1);
	const slot = (index: number) => (desc ? count - 1 - ranks[index] : ranks[index]);
	for (const index of order) starts[slot(index) + 1]++;
	for (let rank = 0; rank < count; rank++) starts[rank + 1] += starts[rank];
	const next = new Uint32Array(order.length);
	for (const index of order) next[starts[slot(index)]++] = index;
	return next;
}
