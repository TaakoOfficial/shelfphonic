/**
 * The words of a PDF page as one string, the same whether read from the file or from the text
 * laid over the drawn page, so that a place in one is a place in the other. A line's end counts
 * as a space.
 */
import type { Span } from './anchor.ts';

/** As pdf.js gives a page's text. Its marks of structure have no words. */
export function pageText(items: readonly object[]): string {
	return items
		.map((item) =>
			'str' in item ? `${String(item.str)}${'hasEOL' in item && item.hasEOL ? ' ' : ''}` : ''
		)
		.join('');
}

interface Piece {
	node: Text | null;
	start: number;
}

/** The text of the layer, or of a copy of part of it, and where each piece of it starts. */
export function layerText(root: Node): { text: string; pieces: Piece[] } {
	let text = '';
	const pieces: Piece[] = [];
	const walk = (node: Node) => {
		if (node.nodeType === Node.TEXT_NODE) {
			pieces.push({ node: node as Text, start: text.length });
			text += (node as Text).data;
		} else if (node.nodeName === 'BR') {
			pieces.push({ node: null, start: text.length });
			text += ' ';
		} else node.childNodes.forEach(walk);
	};
	walk(root);
	return { text, pieces };
}

/** Where a selection starts and ends in the layer's text. Null if it isn't all within it. */
export function spanOf(layer: Element, range: Range): Span | null {
	if (!layer.contains(range.startContainer) || !layer.contains(range.endContainer)) return null;
	const before = document.createRange();
	before.setStart(layer, 0);
	before.setEnd(range.startContainer, range.startOffset);
	const start = layerText(before.cloneContents()).text.length;
	return { start, end: start + layerText(range.cloneContents()).text.length };
}

/** A selection of a stretch of the layer's text. */
export function rangeOf(layer: Element, { start, end }: Span): Range | null {
	const texts = layerText(layer).pieces.filter((p) => p.node !== null);
	const first = texts.findLast((p) => p.start <= start);
	const last = texts.findLast((p) => p.start < end);
	if (!first?.node || !last?.node) return null;
	const range = document.createRange();
	range.setStart(first.node, Math.min(start - first.start, first.node.length));
	range.setEnd(last.node, Math.min(end - last.start, last.node.length));
	return range;
}

/** Takes off every mark, leaving the text as it was laid out. */
export function unmark(layer: Element) {
	const marked = layer.querySelectorAll('reader-mark');
	const parents = new Set(Array.from(marked, (m) => m.parentNode!));
	for (const mark of marked) mark.replaceWith(...mark.childNodes);
	for (const parent of parents) parent.normalize();
}

/** Wraps a stretch of the layer's text in marks. The text is split, not changed. */
export function markSpan(layer: Element, { start, end }: Span, data: Record<string, string>) {
	for (const { node, start: at } of layerText(layer).pieces) {
		if (!node) continue;
		const from = Math.max(start - at, 0);
		const to = Math.min(end - at, node.length);
		if (from >= to) continue;
		if (to < node.length) node.splitText(to);
		const part = from > 0 ? node.splitText(from) : node;
		const element = document.createElement('reader-mark');
		Object.assign(element.dataset, data);
		part.replaceWith(element);
		element.append(part);
	}
}
