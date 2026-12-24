import { describe, expect, it } from 'vitest';
import { answer, keyOf, parseRange, SEALED } from './store.ts';

const url = (address: string) => new URL(address, 'http://here');

describe('what is kept', () => {
	it('names only the addresses the players and readers ask for', () => {
		expect(keyOf(url('/api/v1/files/f/stream'))).toBe('/api/v1/files/f/stream');
		expect(keyOf(url('/api/v1/editions/e/book/pages/3'))).toBe('/api/v1/editions/e/book/pages/3');
		for (const other of [
			'/api/v1/files/f/content',
			'/api/v1/files/f/converted?start_ms=0',
			'/api/v1/works/w',
			'/api/v1/auth/me',
			'/opds/books'
		]) {
			expect(keyOf(url(other)), other).toBeNull();
		}
	});

	it('files a part of a book the same however its name was written', () => {
		const base = '/api/v1/editions/e/book/resource?path=';
		expect(keyOf(url(`${base}a%20b%2Fc.png`))).toBe(keyOf(url(`${base}a+b/c.png`)));
	});

	it('keeps the versions of a cover apart, whatever size is asked', () => {
		const cover = (query: string) => keyOf(url(`/api/v1/works/w/cover?${query}`));
		expect(cover('size=large&v=1')).toBe(cover('v=1'));
		expect(cover('v=1')).not.toBe(cover('v=2'));
	});

	it('reads ranges as the server does', () => {
		expect(parseRange(null, 100)).toBe('whole');
		expect(parseRange('bytes=0-9', 100)).toEqual({ start: 0, end: 10 });
		expect(parseRange('bytes=90-', 100)).toEqual({ start: 90, end: 100 });
		expect(parseRange('bytes=-10', 100)).toEqual({ start: 90, end: 100 });
		expect(parseRange('bytes=50-999', 100)).toEqual({ start: 50, end: 100 });
		expect(parseRange('bytes=100-', 100)).toBe('unsatisfiable');
		expect(parseRange('bytes=-0', 100)).toBe('unsatisfiable');
		for (const odd of ['bytes=9-1', 'bytes=0-1,5-6', 'bytes=-', 'items=0-1']) {
			expect(parseRange(odd, 100), odd).toBe('whole');
		}
	});

	it('answers a range with those bytes, and seals what it hands back', async () => {
		const part = answer(new Blob(['0123456789']), 'audio/mpeg', 'bytes=2-4');
		expect(part.status).toBe(206);
		expect(part.headers.get('content-range')).toBe('bytes 2-4/10');
		expect(part.headers.get('content-security-policy')).toBe(SEALED);
		expect(await part.text()).toBe('234');
		const page = answer(new Blob(['<script>']), 'text/html', null);
		expect(page.headers.get('content-type')).toBe('application/octet-stream');
		const drawing = answer(new Blob(['<svg/>']), 'image/svg+xml', null);
		expect(drawing.headers.get('content-type')).toBe('application/octet-stream');
	});
});
