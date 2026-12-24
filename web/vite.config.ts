import { readFileSync } from 'node:fs';
import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';
import tailwindcss from '@tailwindcss/vite';
import { defineConfig, type Plugin } from 'vitest/config';

/**
 * The PDF reader asks for its picture decoders by name, so they keep theirs. These are the
 * ones written in JavaScript: running WebAssembly is not allowed here.
 */
function pdfDecoders(): Plugin {
	const files = ['jbig2_nowasm_fallback.js', 'openjpeg_nowasm_fallback.js'];
	const licences = ['JBIG2', 'OPENJPEG', 'PDFJS_JBIG2', 'PDFJS_OPENJPEG'].map(
		(n) => `LICENSE_${n}`
	);
	return {
		name: 'pdf-decoders',
		applyToEnvironment: (environment) => environment.name === 'client',
		apply: 'build',
		generateBundle() {
			for (const name of [...files, ...licences]) {
				const source = readFileSync(
					new URL(`node_modules/pdfjs-dist/wasm/${name}`, import.meta.url)
				);
				this.emitFile({ type: 'asset', fileName: `pdfjs/${name}`, source });
			}
		}
	};
}

export default defineConfig({
	plugins: [
		pdfDecoders(),
		tailwindcss(),
		sveltekit({
			adapter: adapter({ fallback: 'index.html' }),
			compilerOptions: { runes: true },
			csp: {
				mode: 'hash',
				directives: {
					'default-src': ['self'],
					'script-src': ['self'],
					// The hash is the style SvelteKit puts on its page announcer for screen readers.
					'style-src': [
						'self',
						'unsafe-hashes',
						'sha256-S8qMpvofolR8Mpjy4kQvEm7m1q8clzU4dfDH0AmvZjo='
					],
					'img-src': ['self', 'data:', 'blob:'],
					'font-src': ['self', 'data:'],
					'connect-src': ['self'],
					'object-src': ['none'],
					'base-uri': ['self']
				}
			}
		})
	],
	server: { proxy: { '/api': 'http://127.0.0.1:8484', '/opds': 'http://127.0.0.1:8484' } },
	test: { include: ['src/**/*.test.ts'] }
});
