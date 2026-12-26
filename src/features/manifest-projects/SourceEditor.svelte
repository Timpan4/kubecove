<script lang="ts">
	import { defaultKeymap, history, historyKeymap } from "@codemirror/commands";
	import { yaml } from "@codemirror/lang-yaml";
	import { syntaxHighlighting } from "@codemirror/language";
	import { EditorState, StateEffect, StateField } from "@codemirror/state";
	import { Decoration, type DecorationSet, EditorView, keymap, lineNumbers } from "@codemirror/view";
	import { onMount } from "svelte";
	import { yamlHighlightStyle } from "@/components/yamlCodeViewerDiagnostics";
	import { loadYamlCodeViewerExtensions } from "@/components/yamlCodeViewerExtensions";
	import type { SourceLocation } from "./project-store.svelte";

	// The shared YAML editor cannot go to a line, and it lints a chart template as broken YAML.
	let { path, text, location, onEdit }: {
		path: string;
		text: string;
		/** A new value moves to its line, also when the line is the same. */
		location: SourceLocation;
		/** Without it the text is read only. */
		onEdit?: (text: string) => void;
	} = $props();

	/** The editor joins lines with a plain newline. The user did not edit a file because of that. */
	const plain = (content: string) => content.replace(/\r\n?/g, "\n");
	const fileText = (content: string) => (/\r\n/.test(text) && !/[^\r]\n/.test(text) ? content.replaceAll("\n", "\r\n") : content);

	let host: HTMLDivElement;
	let view = $state.raw<EditorView | null>(null);

	const markLine = StateEffect.define<number>();
	const markedLine = StateField.define<DecorationSet>({
		create: () => Decoration.none,
		update(marks, transaction) {
			for (const effect of transaction.effects) {
				if (effect.is(markLine)) return Decoration.set([Decoration.line({ class: "source-line", attributes: { "data-source-line": "" } }).range(effect.value)]);
			}
			return marks.map(transaction.changes);
		},
		provide: (field) => EditorView.decorations.from(field),
	});

	onMount(() => {
		let gone = false;
		void loadYamlCodeViewerExtensions().then((shared) => {
			if (gone) return;
			view = new EditorView({
				parent: host,
				state: EditorState.create({
					doc: text,
					extensions: [
						lineNumbers(), history(), keymap.of([...defaultKeymap, ...historyKeymap]), markedLine, syntaxHighlighting(yamlHighlightStyle),
						/\.(ya?ml|json)$|(^|\/)Kustomization$/i.test(path) ? yaml() : [],
						EditorView.contentAttributes.of({ "aria-label": `Source of ${path}`, ...(!onEdit && { "aria-readonly": "true", tabindex: "0" }) }),
						onEdit ? [] : [EditorState.readOnly.of(true), EditorView.editable.of(false)],
						EditorView.updateListener.of((update) => { if (update.docChanged && update.state.doc.toString() !== plain(text)) onEdit?.(fileText(update.state.doc.toString())); }),
						...shared,
					],
				}),
			});
		});
		return () => {
			gone = true;
			view?.destroy();
		};
	});

	$effect(() => {
		if (view && plain(text) !== view.state.doc.toString()) view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: text } });
	});
	$effect(() => {
		const { line, revealed } = location;
		if (!view) return;
		// The button that revealed the text had the focus and is gone.
		if (revealed && document.activeElement === document.body) view.focus();
		if (line === undefined) return;
		// The file can be shorter by now.
		const { from } = view.state.doc.line(Math.min(Math.max(line, 1), view.state.doc.lines));
		view.dispatch({ selection: { anchor: from }, effects: [markLine.of(from), EditorView.scrollIntoView(from, { y: "center" })] });
		view.focus();
	});
</script>

<div bind:this={host} class="source-editor overflow-hidden rounded-md border bg-card focus-within:border-ring"></div>

<style>
	.source-editor :global(.cm-editor) {
		max-height: 50vh;
	}
	.source-editor :global(.cm-scroller) {
		overflow: auto;
	}
	.source-editor :global(.source-line) {
		background: color-mix(in oklab, var(--ring) 22%, transparent);
	}
</style>
