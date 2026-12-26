/**
 * Swipes and taps on a page. A tap in the outer quarter turns towards that side, and so does
 * dragging the page away from it. Links, controls and selected text are left alone.
 */
export function gestures(
	target: HTMLElement | Document,
	turn: (side: 'left' | 'right') => void
): () => void {
	// The book's frame has its own `Document`, so `instanceof` would not know it.
	const whole = target.nodeType === Node.DOCUMENT_NODE;
	const document = whole ? (target as Document) : (target as HTMLElement).ownerDocument;
	const box = whole ? document.documentElement : (target as HTMLElement);
	let start: { x: number; y: number } | null = null;
	let swiped = false;

	function touchstart(event: Event) {
		const { touches } = event as TouchEvent;
		swiped = false;
		start = touches.length === 1 ? { x: touches[0]!.clientX, y: touches[0]!.clientY } : null;
	}
	function touchend(event: Event) {
		const touch = (event as TouchEvent).changedTouches[0];
		if (!start || !touch) return;
		const [x, y] = [touch.clientX - start.x, touch.clientY - start.y];
		start = null;
		// Dragging the handles of a selection is not a swipe.
		if (document.getSelection()?.toString()) return;
		// Dragging across something that scrolls sideways scrolls it.
		const scrolls = !whole && box.scrollWidth > box.clientWidth;
		if (!scrolls && Math.abs(x) > 50 && Math.abs(x) > Math.abs(y) * 1.5) {
			swiped = true;
			turn(x < 0 ? 'right' : 'left');
		}
	}
	function click(event: Event) {
		const { clientX } = event as MouseEvent;
		const element = event.target as Element;
		if (swiped || element.closest('a, button, input, [role="link"], reader-mark, [data-clip]'))
			return;
		if (document.getSelection()?.toString()) return;
		const at = (clientX - (whole ? 0 : box.getBoundingClientRect().left)) / box.clientWidth;
		if (at < 0.25) turn('left');
		else if (at > 0.75) turn('right');
	}

	target.addEventListener('touchstart', touchstart, { passive: true });
	target.addEventListener('touchend', touchend, { passive: true });
	target.addEventListener('click', click);
	return () => {
		target.removeEventListener('touchstart', touchstart);
		target.removeEventListener('touchend', touchend);
		target.removeEventListener('click', click);
	};
}
