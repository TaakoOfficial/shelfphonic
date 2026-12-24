/**
 * A chapter of an EPUB is a hostile web page. It is never shown as it is: it is read into an
 * inert document, and a new page is built from the few elements, attributes and style
 * properties named here. Nothing else gets across, and nothing is passed on as markup.
 */
import { resolvePath } from './position.ts';

const KEPT = new Set(
	`a abbr address article aside b bdi bdo big blockquote br caption center cite code col
	colgroup dd del dfn div dl dt em figcaption figure footer h1 h2 h3 h4 h5 h6 header hr i img
	ins kbd li main mark nav ol p pre q rp rt ruby s samp section small span strong sub sup
	table tbody td tfoot th thead time tr u ul var wbr`.split(/\s+/)
);
/** Dropped with everything inside. Other unknown elements keep their contents. */
const DROPPED = new Set(
	`applet audio base button canvas embed form frame frameset head iframe input link meta
	noscript object script select style template textarea title video`.split(/\s+/)
);
const ATTRIBUTES = ['id', 'class', 'lang', 'dir', 'title', 'alt', 'colspan', 'rowspan', 'start'];
const PROPERTIES = [
	'display',
	'font-size',
	'font-style',
	'font-variant',
	'font-weight',
	'list-style-type',
	'margin-bottom',
	'margin-left',
	'margin-right',
	'margin-top',
	'padding-left',
	'text-align',
	'text-decoration-line',
	'text-indent',
	'text-transform',
	'vertical-align',
	'white-space'
];
const MAX_PICTURES = 500;
const MAX_DEPTH = 100;
const MAX_NODES = 200_000;
const MAX_RULES = 3000;

export function parseChapter(text: string): Document {
	const strict = new DOMParser().parseFromString(text, 'application/xhtml+xml');
	// Many books are not quite well-formed. The forgiving parser is just as inert.
	return strict.getElementsByTagName('parsererror').length
		? new DOMParser().parseFromString(text, 'text/html')
		: strict;
}

/** The stylesheets a chapter asks for, and those written into it. */
export function stylesOf(source: Document, from: string): { files: string[]; inline: string[] } {
	const files = Array.from(source.querySelectorAll('link'))
		.filter((link) => /(^|\s)stylesheet(\s|$)/i.test(link.getAttribute('rel') ?? ''))
		.map((link) => resolvePath(from, link.getAttribute('href') ?? '')?.path)
		.filter((path): path is string => Boolean(path))
		.slice(0, 20);
	const inline = Array.from(source.querySelectorAll('style'), (style) => style.textContent ?? '');
	return { files, inline };
}

/** The declarations of one rule that are only about how text looks. */
function harmless(style: CSSStyleDeclaration): [string, string][] {
	return PROPERTIES.flatMap((property): [string, string][] => {
		const value = style.getPropertyValue(property);
		if (!value || /url\(|var\(|\\|[{};]/i.test(value)) return [];
		// Text must stay where it can be paged, and follow the chosen size.
		if (property === 'display' && !/^(none|block|inline|inline-block|list-item)$/.test(value)) {
			return [];
		}
		if (property === 'font-size' && !/(%|em|smaller|larger|small|large|medium)$/.test(value)) {
			return [];
		}
		return [[property, value]];
	});
}

/** A book's stylesheet, reduced to typography. No rule in the result can load anything. */
export function safeRules(css: string): string[] {
	const sheet = new CSSStyleSheet();
	try {
		// Parses only: `@import` is ignored, and nothing is fetched by a sheet nobody uses.
		sheet.replaceSync(css);
	} catch {
		return [];
	}
	return Array.from(sheet.cssRules)
		.slice(0, MAX_RULES)
		.flatMap((rule) => {
			if (!(rule instanceof CSSStyleRule)) return [];
			const kept = harmless(rule.style).map(([property, value]) => `${property}:${value}`);
			return kept.length ? [`${rule.selectorText}{${kept.join(';')}}`] : [];
		});
}

export interface Links {
	/** The path of the chapter being shown. */
	chapter: string;
	/** The address a picture inside the book is loaded from. */
	image: (path: string) => string;
}

/** Builds the chapter again, in `target`. */
export function rebuild(source: Document, target: Document, links: Links): DocumentFragment {
	const result = target.createDocumentFragment();
	let nodes = 0;
	const body = source.querySelector('body') ?? source.documentElement;

	// Each picture is a request to the server, so a chapter may only have so many.
	let pictures = 0;

	function picture(href: string, alt: string): HTMLImageElement | null {
		if (++pictures > MAX_PICTURES) return null;
		const found = resolvePath(links.chapter, href);
		if (!found) return null;
		const image = target.createElement('img');
		image.alt = alt;
		image.src = links.image(found.path);
		return image;
	}

	function copy(from: Node, to: Node, depth: number) {
		for (const child of from.childNodes) {
			if (++nodes > MAX_NODES || depth > MAX_DEPTH) return;
			if (child.nodeType === Node.TEXT_NODE || child.nodeType === Node.CDATA_SECTION_NODE) {
				to.appendChild(target.createTextNode(child.textContent ?? ''));
				continue;
			}
			if (child.nodeType !== Node.ELEMENT_NODE) continue;
			const element = child as Element;
			const name = element.localName.toLowerCase();
			if (name === 'svg') {
				// Covers are often a drawing that only holds a picture.
				for (const inner of element.getElementsByTagName('image')) {
					const href =
						inner.getAttribute('href') ??
						inner.getAttributeNS('http://www.w3.org/1999/xlink', 'href') ??
						inner.getAttribute('xlink:href') ??
						'';
					const image = picture(href, '');
					if (image) to.appendChild(image);
				}
				continue;
			}
			if (DROPPED.has(name)) continue;
			if (!KEPT.has(name)) {
				copy(element, to, depth + 1);
				continue;
			}
			if (name === 'img') {
				const image = picture(element.getAttribute('src') ?? '', element.getAttribute('alt') ?? '');
				if (image) {
					carry(element, image);
					to.appendChild(image);
				}
				continue;
			}
			const made = target.createElement(name);
			carry(element, made);
			if (name === 'a') {
				const href = element.getAttribute('href');
				const found = href ? resolvePath(links.chapter, href) : null;
				if (found) {
					// No `href`: following a link is the reader's job, and the frame stays put.
					made.dataset.path = found.path;
					made.dataset.anchor = found.anchor;
					made.setAttribute('role', 'link');
					made.tabIndex = 0;
				} else if (href) {
					made.title = href;
				}
			}
			copy(element, made, depth + 1);
			to.appendChild(made);
		}
	}

	function carry(from: Element, to: HTMLElement) {
		for (const name of ATTRIBUTES) {
			const value = from.getAttribute(name);
			if (value !== null) to.setAttribute(name, value);
		}
		const lang = from.getAttribute('xml:lang');
		if (lang) to.lang = lang;
		const inline = from.getAttribute('style');
		if (inline) {
			const sheet = new CSSStyleSheet();
			sheet.replaceSync(`x{${inline}}`);
			const rule = sheet.cssRules[0];
			if (rule instanceof CSSStyleRule) {
				for (const [property, value] of harmless(rule.style)) to.style.setProperty(property, value);
			}
		}
	}

	copy(body, result, 0);
	return result;
}
