// "Shelf folder": an example Shelfphonic plugin that works from one folder of yours.
// Node 22 or newer, nothing else. See docs/development/plugins.md for the protocol.
//
//   PLUGIN_DATA/secret        the signing secret Shelfphonic showed at approval
//   PLUGIN_DATA/books/        EPUB files named "Author - Title.epub", offered as a source
//   PLUGIN_DATA/records.json  your own details of books, offered in "Look up details"
//   PLUGIN_DATA/covers/       cover pictures that records.json names
//   PLUGIN_DATA/shelf/        audiobooks and ebooks a library can read from here
//   PLUGIN_DATA/inbox/        when this changes, a library scan is asked for
//   PLUGIN_DATA/events.log    what Shelfphonic said happened (written here)
import { createHmac, timingSafeEqual } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { appendFile, lstat, readFile, readdir, stat, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { basename, join } from 'node:path';
import { pipeline } from 'node:stream/promises';

const data = process.env.PLUGIN_DATA ?? '.';
const host = process.env.PLUGIN_HOST ?? '127.0.0.1';
const port = Number(process.env.PLUGIN_PORT ?? 9191);
/** How old a request may be, in seconds. */
const FRESH = 300;
/** Files in one page of a listing. */
const PAGE = Number(process.env.PLUGIN_PAGE ?? 500);
const MAX_BODY = 32 * 1024 * 1024;

const manifest = {
	manifest: 1,
	id: 'org.shelfphonic.example.shelf-folder',
	name: 'Shelf folder',
	version: '1.1.0',
	description: 'Books, records and lists from one folder on your own machine.',
	protocols: [1],
	kinds: ['metadata', 'content', 'notifications', 'automation', 'export', 'import', 'storage'],
	permissions: [
		'metadata.search',
		'metadata.match_many',
		'storage.read',
		'content.search',
		'events.books.added',
		'events.request.created',
		'libraries.read',
		'libraries.scan',
		'podcasts.refresh',
		'backups.create',
		'catalog.read',
		'files.import'
	],
	settings: [
		{
			key: 'library',
			label: 'Library to scan when the inbox changes',
			type: 'text',
			help: 'Its name, exactly. Leave empty to scan nothing.'
		},
		{
			key: 'refresh_podcasts',
			label: 'Read the podcast feeds again when the inbox changes',
			type: 'boolean',
			default: false
		},
		{
			key: 'backup',
			label: 'Back up the database when the inbox changes',
			type: 'boolean',
			default: false
		},
		{ key: 'series_column', label: 'Put series in the export', type: 'boolean', default: true }
	],
	every_minutes: 60,
	content: { contents: 'ebooks' },
	export: { file_name: 'catalogue.csv' }
};

/** An error whose message the administrator may see. */
class Refusal extends Error {
	constructor(status, message) {
		super(message);
		this.status = status;
	}
}

/** A name that is one file and nothing else. */
function only(name) {
	if (typeof name !== 'string' || name !== basename(name) || name.startsWith('.')) {
		throw new Refusal(404, 'No such file.');
	}
	return name;
}

const entries = async (folder) =>
	(await readdir(join(data, folder), { withFileTypes: true }).catch(() => []))
		.filter((entry) => entry.isFile())
		.map((entry) => entry.name)
		.sort();

/**
 * Where something asked for is in the shelf. Only names inside it: nothing that climbs out,
 * starts with a dot or holds a separator of another system.
 */
function onShelf(folder, path = '') {
	const parts = [folder, path].flatMap((value) => {
		if (typeof value !== 'string') throw new Refusal(404, 'No such file.');
		return value === '' ? [] : value.split('/');
	});
	if (parts.some((part) => !part || part.startsWith('.') || /[\\\0]/.test(part))) {
		throw new Refusal(404, 'No such file.');
	}
	return join(data, 'shelf', ...parts);
}

/** A file or folder of the shelf, or a refusal. Links are not followed out of it. */
async function found(path) {
	const about = await lstat(path).catch(() => null);
	if (!about || (!about.isFile() && !about.isDirectory())) {
		throw new Refusal(404, 'No such file.');
	}
	return about;
}

/** Every file below a folder, as paths from it. Links and hidden files are left out. */
async function walk(folder, under = '', files = [], unreadable = []) {
	let inside;
	try {
		inside = await readdir(join(folder, under), { withFileTypes: true });
	} catch {
		// Said, so that nothing there is taken for deleted.
		unreadable.push(under);
		return { files, unreadable };
	}
	for (const entry of inside) {
		if (entry.name.startsWith('.')) continue;
		const path = under ? `${under}/${entry.name}` : entry.name;
		if (entry.isDirectory()) await walk(folder, path, files, unreadable);
		else if (entry.isFile()) files.push(path);
	}
	return { files, unreadable };
}

/** "Author - Title.epub" */
function described(file) {
	const stem = file.replace(/\.epub$/i, '');
	const at = stem.indexOf(' - ');
	return at < 0
		? { title: stem, authors: [] }
		: { title: stem.slice(at + 3), authors: [stem.slice(0, at)] };
}

const records = async () => {
	try {
		return JSON.parse(await readFile(join(data, 'records.json'), 'utf8'));
	} catch (error) {
		if (error.code === 'ENOENT') return [];
		throw new Refusal(500, 'records.json can’t be read.');
	}
};

/** One cell of CSV. A leading =, +, - or @ would be run by a spreadsheet. */
function cell(value) {
	let text = String(value ?? '');
	if (/^[=+\-@\t\r]/.test(text)) text = `'${text}`;
	return /[",\r\n]/.test(text) ? `"${text.replaceAll('"', '""')}"` : text;
}

/** Rows of cells, with quoted cells that may hold commas and line breaks. */
function csv(text) {
	const rows = [[]];
	let value = '';
	let quoted = false;
	for (let i = 0; i < text.length; i++) {
		const c = text[i];
		if (quoted) {
			if (c === '"' && text[i + 1] === '"') value += text[++i];
			else if (c === '"') quoted = false;
			else value += c;
		} else if (c === '"') quoted = true;
		else if (c === ',' || c === '\n') {
			rows.at(-1).push(value);
			value = '';
			if (c === '\n') rows.push([]);
		} else if (c !== '\r') value += c;
	}
	rows.at(-1).push(value);
	return rows.filter((row) => row.some((v) => v.trim() !== ''));
}

/** When anything in the inbox last changed, or 0. */
async function inboxChanged() {
	let newest = 0;
	for (const file of await entries('inbox')) {
		newest = Math.max(newest, Math.floor((await stat(join(data, 'inbox', file))).mtimeMs));
	}
	return newest;
}

const operations = {
	ping: () => ({ ok: true }),

	'metadata.search': async ({ title, author }) => {
		const wanted = title.toLowerCase();
		const by = (author ?? '').toLowerCase();
		const matches = (await records())
			.filter((r) => r.title.toLowerCase().includes(wanted))
			.filter((r) => !by || (r.authors ?? []).some((a) => a.toLowerCase().includes(by)))
			.map(({ cover, ...record }) => ({ ...record, has_cover: Boolean(cover) }));
		return { matches };
	},

	'metadata.cover': async ({ match_id }) => {
		const record = (await records()).find((r) => r.id === match_id);
		if (!record?.cover) throw new Refusal(404, 'No cover.');
		return { file: join(data, 'covers', only(record.cover)) };
	},

	// One page of everything below a folder. The cursor is the last path already sent.
	'storage.list': async ({ folder, cursor }) => {
		const root = onShelf(folder);
		if (!(await found(root)).isDirectory()) throw new Refusal(404, 'No such folder.');
		const { files, unreadable } = await walk(root);
		files.sort();
		const after = cursor ? files.filter((path) => path > cursor) : files;
		const page = after.slice(0, PAGE);
		const listed = await Promise.all(
			page.map(async (path) => {
				const about = await stat(join(root, path));
				return { path, size: about.size, modified_ms: Math.floor(about.mtimeMs) };
			})
		);
		return {
			files: listed,
			unreadable: cursor ? [] : unreadable,
			cursor: after.length > page.length ? page.at(-1) : null
		};
	},

	'storage.stat': async ({ folder, path }) => {
		const about = await found(onShelf(folder, path));
		if (about.isDirectory()) return { folder: true };
		return { size: about.size, modified_ms: Math.floor(about.mtimeMs) };
	},

	// The bytes from `start` up to `end`, or the whole file when both are null.
	'storage.read': async ({ folder, path, start, end }) => {
		const file = onShelf(folder, path);
		const about = await found(file);
		if (!about.isFile()) throw new Refusal(404, 'No such file.');
		if (start === null) return { file };
		if (!(start >= 0 && end > start && end <= about.size)) {
			throw new Refusal(416, 'No such part.');
		}
		return { file, part: { start, end, size: about.size } };
	},

	'content.search': async ({ query, page }) => {
		const wanted = query.toLowerCase();
		const found = (await entries('books')).filter(
			(file) => file.toLowerCase().endsWith('.epub') && file.toLowerCase().includes(wanted)
		);
		return {
			items: found.slice(page * 20, page * 20 + 20).map((id) => ({ id, ...described(id) })),
			has_more: found.length > (page + 1) * 20
		};
	},

	'content.plan': async ({ item_id }) => {
		const file = only(item_id);
		if (!(await entries('books')).includes(file)) throw new Refusal(404, 'No such book.');
		return { ...described(file), files: [{ name: file, kind: 'epub', ref: file }] };
	},

	'content.file': ({ ref }) => ({ file: join(data, 'books', only(ref)) }),

	event: async (input) => {
		await appendFile(join(data, 'events.log'), `${JSON.stringify(input)}\n`);
		return {};
	},

	'schedule.run': async ({ libraries = [] }, config) => {
		const library = libraries.find((l) => l.name === config.library);
		if (config.library && !library) {
			throw new Refusal(422, `There is no library called ${config.library}.`);
		}
		const changed = await inboxChanged();
		const seen = Number(await readFile(join(data, 'inbox.seen'), 'utf8').catch(() => 0));
		if (changed <= seen) return { actions: [] };
		const actions = [];
		if (library) actions.push({ type: 'scan_library', library_id: library.id });
		if (config.refresh_podcasts) actions.push({ type: 'refresh_podcasts' });
		if (config.backup) actions.push({ type: 'create_backup' });
		if (actions.length) await writeFile(join(data, 'inbox.seen'), String(changed));
		return { actions };
	},

	'export.run': ({ books }, config) => {
		const series = config.series_column !== false;
		const rows = [['Title', 'Authors', 'Year', 'Formats', ...(series ? ['Series'] : [])]];
		for (const book of books) {
			rows.push([
				book.subtitle ? `${book.title}: ${book.subtitle}` : book.title,
				book.authors.join('; '),
				book.published_year,
				book.formats.join('; '),
				...(series
					? [book.series.map((s) => [s.name, s.sequence].filter(Boolean).join(' #')).join('; ')]
					: [])
			]);
		}
		return { bytes: rows.map((row) => `${row.map(cell).join(',')}\r\n`).join('') };
	},

	// A CSV with "Title" and "Author" columns, such as the export of a reading site.
	'import.parse': ({ file_name, content_base64 }) => {
		const text = Buffer.from(content_base64, 'base64').toString('utf8').replace(/^\uFEFF/, '');
		const [header = [], ...rows] = csv(text);
		const column = (name) => header.findIndex((h) => h.trim().toLowerCase() === name);
		const title = column('title');
		const author = column('author');
		if (title < 0) throw new Refusal(422, 'The file needs a column called Title.');
		return {
			name: file_name.replace(/\.[^.]*$/, ''),
			books: rows.map((row) => ({
				title: row[title] ?? '',
				authors: author >= 0 && row[author]?.trim() ? [row[author].trim()] : []
			}))
		};
	}
};

/** Ids of requests already answered, with when, oldest first, so that none is accepted twice. */
const answered = new Map();

async function verified(request, body) {
	const secret = (await readFile(join(data, 'secret'), 'utf8').catch(() => '')).trim();
	if (!secret) throw new Refusal(401, 'The plugin has not been given its secret yet.');
	const timestamp = request.headers['x-shelfphonic-timestamp'];
	const mac = createHmac('sha256', secret).update(`${timestamp}.`).update(body).digest('hex');
	const expected = Buffer.from(`sha256=${mac}`);
	const given = Buffer.from(String(request.headers['x-shelfphonic-signature']));
	const now = Date.now() / 1000;
	if (
		given.length !== expected.length ||
		!timingSafeEqual(given, expected) ||
		!(Math.abs(now - Number(timestamp)) <= FRESH)
	) {
		throw new Refusal(401, 'The signature does not match. Is the secret the right one?');
	}
}

async function answer(request, response) {
	const json = (status, value) =>
		response.writeHead(status, { 'content-type': 'application/json' }).end(JSON.stringify(value));
	try {
		if (request.method === 'GET' && request.url === '/manifest') return json(200, manifest);
		if (request.method !== 'POST' || request.url !== '/call') return json(404, {});
		const chunks = [];
		let size = 0;
		for await (const chunk of request) {
			size += chunk.length;
			if (size > MAX_BODY) throw new Refusal(413, 'Too large.');
			chunks.push(chunk);
		}
		const body = Buffer.concat(chunks);
		await verified(request, body);
		const { id, operation, config, input } = JSON.parse(body.toString('utf8'));
		// Kept in the order they were answered, so the old ones are at the front. A scan of a
		// library stored here asks thousands of things.
		for (const [old, at] of answered) {
			if (Date.now() - at <= 2 * FRESH * 1000) break;
			answered.delete(old);
		}
		if (answered.has(id)) throw new Refusal(409, 'That request was answered already.');
		if (!Object.hasOwn(operations, operation)) throw new Refusal(404, 'Unknown operation.');
		const result = await operations[operation](input, config);
		// Only once done: a failed request is sent again under the same id.
		answered.set(id, Date.now());
		if (result.file) {
			const { size } = await stat(result.file).catch(() => {
				throw new Refusal(404, 'No such file.');
			});
			const { part } = result;
			response.writeHead(part ? 206 : 200, {
				'content-type': 'application/octet-stream',
				'content-length': part ? part.end - part.start : size,
				...(part && { 'content-range': `bytes ${part.start}-${part.end - 1}/${part.size}` })
			});
			// A stream's `end` is the last byte, not the one after it.
			const options = part ? { start: part.start, end: part.end - 1 } : {};
			return await pipeline(createReadStream(result.file, options), response);
		}
		if (result.bytes !== undefined) {
			response.writeHead(200, { 'content-type': 'application/octet-stream' });
			return response.end(result.bytes);
		}
		return json(200, result);
	} catch (error) {
		if (!(error instanceof Refusal)) console.error(error);
		if (response.headersSent) return response.destroy();
		return json(error.status ?? 500, {
			error: error instanceof Refusal ? error.message : 'The plugin failed. See its log.'
		});
	}
}

const server = createServer(answer);
server.listen(port, host, () => console.log(`listening on ${server.address().port}`));
