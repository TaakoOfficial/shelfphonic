// Starts the real server with an empty data folder and a few generated books.
import { execFileSync, spawn } from 'node:child_process';
import { createHash, generateKeyPairSync, randomUUID, sign } from 'node:crypto';
import { createServer } from 'node:http';
import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { crc32 } from 'node:zlib';

const listen = process.env.E2E_PORT || '14284';
// One folder for each port, emptied first: the runner kills this process, so it can't tidy up after.
const root = join(tmpdir(), `shelfphonic-e2e-${listen}`);
rmSync(root, { recursive: true, force: true });
mkdirSync(root);
const media = join(root, 'media');

/** @param {string} file @param {Record<string, string>} tags @param {string} [art] @param {number} [seconds] */
function audiobook(file, tags, art, seconds = 1) {
	const path = join(media, file);
	mkdirSync(dirname(path), { recursive: true });
	const metadata = Object.entries(tags).flatMap(([k, v]) => ['-metadata', `${k}=${v}`]);
	const picture = art
		? [
				'-f',
				'lavfi',
				'-i',
				`color=${art}:s=500x500`,
				'-map',
				'0',
				'-map',
				'1',
				'-frames:v',
				'1',
				'-c:v',
				'mjpeg',
				'-disposition:v',
				'attached_pic'
			]
		: [];
	execFileSync('ffmpeg', [
		'-v',
		'error',
		'-nostdin',
		'-f',
		'lavfi',
		'-i',
		`sine=duration=${seconds}`,
		...picture,
		...metadata,
		'-b:a',
		'32k',
		path
	]);
}
// Long enough to play, and in a format every browser knows.
for (const [track, title] of ['The Rabbit-Hole', 'The Pool of Tears'].entries()) {
	const tags = { album: 'Alice', artist: 'Lewis Carroll', title, track: `${track + 1}` };
	audiobook(`Lewis Carroll/Alice/${track + 1}.mp3`, tags, undefined, 40);
}
audiobook(
	'Mary Shelley/Frankenstein.m4b',
	{
		album: 'Frankenstein',
		artist: 'Mary Shelley',
		composer: 'Dan Stevens',
		date: '1818',
		genre: 'Gothic'
	},
	'0x5b7a8c'
);
audiobook(
	'H. G. Wells/The Time Machine/The Time Machine.mp3',
	{
		album: 'The Time Machine',
		artist: 'H. G. Wells',
		series: 'Scientific Romances',
		'series-part': '1'
	},
	'0xa8763e'
);
audiobook('Jules Verne/Around the World in Eighty Days.m4b', {
	album: 'Around the World in Eighty Days',
	artist: 'Jules Verne'
});
/** @type {[string, string][]} */
const pdfs = [
	['Jane Austen', 'Emma'],
	['Bram Stoker', 'Dracula'],
	['Emily Brontë', 'Wuthering Heights']
];
for (const [author, title] of pdfs) {
	const path = join(media, author, `${title}.pdf`);
	mkdirSync(dirname(path), { recursive: true });
	writeFileSync(path, `%PDF-1.4 ${title}`);
}
writeFileSync(join(import.meta.dirname, '.media-path'), media);

/** An Audiobookshelf backup: a ZIP file, here without compression, around a database. */
function backup() {
	const path = join(root, 'absdatabase.sqlite');
	const db = new DatabaseSync(path);
	const all = JSON.stringify({ download: true, accessAllLibraries: true, accessAllTags: true });
	const mark = JSON.stringify([{ libraryItemId: 'i1', time: 5, title: 'Down the hole' }]);
	const at = "'2024-05-05 10:00:00.000 +00:00'";
	db.exec(`
		CREATE TABLE users (id, username, pash, type, isActive, isLocked, permissions, bookmarks, createdAt);
		CREATE TABLE libraries (id, name, displayOrder, mediaType);
		CREATE TABLE libraryFolders (id, path, libraryId);
		CREATE TABLE books (id, title, isbn, asin, explicit, duration, audioFiles);
		CREATE TABLE authors (id, name);
		CREATE TABLE bookAuthors (bookId, authorId);
		CREATE TABLE libraryItems (id, relPath, mediaId, mediaType, libraryId, libraryFolderId);
		CREATE TABLE mediaProgresses (mediaItemId, mediaItemType, currentTime, isFinished, ebookProgress,
			finishedAt, createdAt, updatedAt, userId);
		CREATE TABLE devices (id, deviceId, clientName, clientVersion, deviceName, deviceVersion, extraData);
		CREATE TABLE playbackSessions (id, mediaItemId, mediaItemType, mediaPlayer, startTime, currentTime,
			timeListening, date, createdAt, updatedAt, userId, deviceId);
		CREATE TABLE collections (id, name, description, createdAt);
		CREATE TABLE collectionBooks (collectionId, bookId, "order");
		CREATE TABLE playlists (id, name, description, createdAt, userId);
		CREATE TABLE playlistMediaItems (playlistId, mediaItemId, mediaItemType, "order");
		INSERT INTO users VALUES ('r', 'root', NULL, 'root', 1, 0, '${all}', '${mark}', ${at}),
			('l', 'listener', NULL, 'user', 1, 0, '${all}', '[]', ${at}),
			('g', 'guest', NULL, 'guest', 1, 0, '${all}', '[]', ${at});
		INSERT INTO libraries VALUES ('lib', 'Books', 1, 'book');
		INSERT INTO libraryFolders VALUES ('f', '/audiobooks', 'lib');
		INSERT INTO books VALUES ('b1', 'Alice', NULL, NULL, 0, 80, '[{}]'),
			('b2', 'The Time Machine', NULL, NULL, 0, 1, '[{}]'), ('b3', 'Lost', NULL, NULL, 0, 9, '[{}]');
		INSERT INTO libraryItems VALUES ('i1', 'Lewis Carroll/Alice', 'b1', 'book', 'lib', 'f'),
			('i2', 'H. G. Wells/The Time Machine', 'b2', 'book', 'lib', 'f'),
			('i3', 'Nobody/Lost', 'b3', 'book', 'lib', 'f');
		INSERT INTO mediaProgresses VALUES ('b1', 'book', 50, 0, 0, NULL, ${at}, ${at}, 'r'),
			('b3', 'book', 5, 0, 0, NULL, ${at}, ${at}, 'l');
	`);
	db.close();
	return zip([['absdatabase.sqlite', readFileSync(path)]]);
}

/** A ZIP file, without compression. @param {[string, string | Buffer][]} entries */
function zip(entries) {
	const parts = [];
	const directory = [];
	let offset = 0;
	for (const [file, content] of entries) {
		const data = Buffer.from(content);
		const name = Buffer.from(file);
		/** @param {number} signature @param {number} size @param {boolean} central */
		const header = (signature, size, central) => {
			const out = Buffer.alloc(size);
			let at = out.writeUInt32LE(signature);
			if (central) at = out.writeUInt16LE(20, at);
			at = out.writeUInt16LE(20, at) + 8; // No flags, no compression, no date.
			at = out.writeUInt32LE(crc32(data), at);
			at = out.writeUInt32LE(data.length, at);
			at = out.writeUInt32LE(data.length, at);
			out.writeUInt16LE(name.length, at);
			if (central) out.writeUInt32LE(offset, 42);
			return Buffer.concat([out, name]);
		};
		const local = header(0x04034b50, 30, false);
		parts.push(local, data);
		directory.push(header(0x02014b50, 46, true));
		offset += local.length + data.length;
	}
	const central = Buffer.concat(directory);
	const end = Buffer.alloc(22);
	end.writeUInt32LE(0x06054b50);
	end.writeUInt16LE(entries.length, 8);
	end.writeUInt16LE(entries.length, 10);
	end.writeUInt32LE(central.length, 12);
	end.writeUInt32LE(offset, 16);
	return Buffer.concat([...parts, central, end]);
}
writeFileSync(join(import.meta.dirname, '.backup.audiobookshelf'), backup());

// Books to read, in a folder of their own that a test adds as a second library.
const reading = join(root, 'reading');
mkdirSync(reading, { recursive: true });

/** @param {string} colour @param {string} size */
function picture(colour, size) {
	const path = join(root, `${colour}.png`);
	execFileSync('ffmpeg', [
		...['-v', 'error', '-nostdin', '-y', '-f', 'lavfi', '-i', `color=${colour}:s=${size}`],
		...['-frames:v', '1', path]
	]);
	return readFileSync(path);
}

writeFileSync(
	join(reading, 'Comic.cbz'),
	zip(
		['red', 'green', 'blue', 'yellow', 'purple'].map((colour, i) => [
			`${i + 1}.png`,
			picture(colour, '600x900')
		])
	)
);

// A book that tries to run scripts and to call home in every way it can.
const away = 'http://tracker.invalid';
const paragraphs = (/** @type {string} */ word) =>
	Array.from(
		{ length: 60 },
		(_, i) => `<p>${word} paragraph ${i + 1}. ${'The quiet river ran on. '.repeat(8)}</p>`
	).join('');
const hostile = `
	<script>window.parent.document.title = 'taken';</script>
	<img src="${away}/pixel.png" alt="remote"/>
	<img src="missing.png" onerror="window.parent.document.title='taken'" alt="broken"/>
	<iframe src="${away}/frame"></iframe>
	<object data="${away}/object"></object>
	<video src="${away}/video" poster="${away}/poster"></video>
	<form action="${away}/form"><input type="image" src="${away}/input"/></form>
	<svg onload="window.parent.document.title='taken'"><image href="${away}/svg.png"/></svg>
	<p style="background:url(${away}/inline.png); font-style: italic">Styled from within.</p>
	<p><a href="javascript:window.parent.document.title='taken'">A script link</a>
	<a href="${away}/page">A link elsewhere</a> <a href="two.xhtml#middle">Skip to the middle</a></p>`;
const chapter = (/** @type {string} */ title, /** @type {string} */ body) =>
	`<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head>
	<title>${title}</title><link rel="stylesheet" href="book.css"/>
	<link rel="stylesheet" href="${away}/remote.css"/><meta http-equiv="refresh" content="0;url=${away}"/>
	</head><body onload="window.parent.document.title='taken'"><h1>${title}</h1>${body}</body></html>`;
writeFileSync(
	join(reading, 'Hostile.epub'),
	zip([
		[
			'META-INF/container.xml',
			'<container><rootfiles><rootfile full-path="b.opf"/></rootfiles></container>'
		],
		[
			'b.opf',
			`<package><metadata><dc:title>Hostile</dc:title></metadata><manifest>
			<item id="n" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
			<item id="a" href="one.xhtml" media-type="application/xhtml+xml"/>
			<item id="b" href="two.xhtml" media-type="application/xhtml+xml"/>
			</manifest><spine><itemref idref="a"/><itemref idref="b"/></spine></package>`
		],
		[
			'nav.xhtml',
			`<html xmlns:epub="e"><body><nav epub:type="toc"><ol>
			<li><a href="one.xhtml">The First Part</a></li><li><a href="two.xhtml">The Second Part</a></li>
			</ol></nav></body></html>`
		],
		[
			'book.css',
			`@import url(${away}/import.css);
			body { background: url(${away}/body.png); }
			p { background-image: url(${away}/p.png); text-indent: 1.5em; }
			@font-face { font-family: x; src: url(${away}/font.woff); }`
		],
		['one.xhtml', chapter('The First Part', hostile + paragraphs('First'))],
		[
			'two.xhtml',
			chapter(
				'The Second Part',
				paragraphs('Second') +
					'<h2 id="middle">The middle</h2>' +
					paragraphs('Later') +
					'<p><img src="dot.png" alt="A dot"/></p>'
			)
		],
		['dot.png', picture('teal', '120x120')]
	])
);

/**
 * A black square in JBIG2, as scanned books have: a page of black by default, and its end.
 * No byte is above 127, so it survives being written as text.
 */
function jbig2() {
	const word = (/** @type {number} */ n) => [0, 0, 0, n];
	const segment = (
		/** @type {number} */ n,
		/** @type {number} */ type,
		/** @type {number[]} */ data
	) => [...word(n), type, 0, 1, ...word(data.length), ...data];
	const information = [...word(64), ...word(64), ...word(0), ...word(0), 4, 0, 0];
	return String.fromCharCode(...segment(0, 48, information), ...segment(1, 49, []));
}

/** A two-page PDF with a table of contents, and a picture on the second page. */
function pdf() {
	const content = (/** @type {string} */ text, picture = '') => {
		const stream = `BT /F1 36 Tf 72 700 Td (${text}) Tj ET q 400 0 0 400 100 100 cm ${picture} Q`;
		return `<< /Length ${stream.length} >>\nstream\n${stream}\nendstream`;
	};
	const sheet = (/** @type {number} */ body) =>
		`<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents ${body} 0 R ` +
		'/Resources << /Font << /F1 7 0 R >> /XObject << /Im 10 0 R >> >> >>';
	const image = jbig2();
	const objects = [
		'<< /Type /Catalog /Pages 2 0 R /Outlines 8 0 R >>',
		'<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>',
		sheet(5),
		sheet(6),
		content('Words on the first page'),
		content('Words on the second page', '/Im Do'),
		'<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>',
		'<< /Type /Outlines /First 9 0 R /Last 9 0 R /Count 1 >>',
		'<< /Title (The second page) /Parent 8 0 R /Dest [4 0 R /Fit] >>',
		'<< /Type /XObject /Subtype /Image /Width 64 /Height 64 /ColorSpace /DeviceGray ' +
			`/BitsPerComponent 1 /Filter /JBIG2Decode /Length ${image.length} >>\nstream\n${image}\nendstream`
	];
	let out = '%PDF-1.4\n';
	const offsets = objects.map((body, i) => {
		const at = out.length;
		out += `${i + 1} 0 obj\n${body}\nendobj\n`;
		return `${String(at).padStart(10, '0')} 00000 n \n`;
	});
	const xref = out.length;
	out += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n${offsets.join('')}`;
	return `${out}trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`;
}
writeFileSync(join(reading, 'Paper.pdf'), pdf());

// A book that reads itself aloud: media overlays, with a silent gap after each sentence of the
// first chapter, a chapter without narration, and a last one whose recording runs straight on.
const aloud = join(root, 'aloud');
mkdirSync(aloud, { recursive: true });
/** @param {number} seconds */
function tone(seconds) {
	const path = join(root, `tone-${seconds}.mp3`);
	execFileSync('ffmpeg', [
		...['-v', 'error', '-nostdin', '-y', '-f', 'lavfi', '-i', `sine=duration=${seconds}`],
		...['-b:a', '32k', path]
	]);
	return readFileSync(path);
}
/** @param {string} title @param {string[]} sentences */
const spoken = (title, sentences) =>
	`<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head>
	<title>${title}</title></head><body><h1>${title}</h1>${sentences
		.map(
			(text, i) =>
				`<p><span id="s${i + 1}">${text}</span> <span>${'And so it went. '.repeat(30)}</span></p>`
		)
		.join('')}</body></html>`;
/** @param {string} page @param {string} audio @param {[number, number | null][]} times */
const overlay = (page, audio, times) =>
	`<smil xmlns="http://www.w3.org/ns/SMIL" version="3.0"><body><seq>${times
		.map(
			([begin, end], i) =>
				`<par><text src="${page}#s${i + 1}"/><audio src="${audio}" clipBegin="${begin}s"${
					end === null ? '' : ` clipEnd="${end}s"`
				}/></par>`
		)
		.join('')}</seq></body></smil>`;
const numbered = (/** @type {string} */ word, /** @type {number} */ count) =>
	Array.from({ length: count }, (_, i) => `${word} sentence number ${i + 1}.`);
writeFileSync(
	join(aloud, 'Aloud.epub'),
	zip([
		[
			'META-INF/container.xml',
			'<container><rootfiles><rootfile full-path="b.opf"/></rootfiles></container>'
		],
		[
			'b.opf',
			`<package><metadata><dc:title>Aloud</dc:title></metadata><manifest>
			<item id="a" href="one.xhtml" media-type="application/xhtml+xml" media-overlay="ma"/>
			<item id="b" href="two.xhtml" media-type="application/xhtml+xml"/>
			<item id="c" href="three.xhtml" media-type="application/xhtml+xml" media-overlay="mc"/>
			<item id="ma" href="one.smil" media-type="application/smil+xml"/>
			<item id="mc" href="three.smil" media-type="application/smil+xml"/>
			</manifest><spine><itemref idref="a"/><itemref idref="b"/><itemref idref="c"/></spine></package>`
		],
		['one.xhtml', spoken('Told', numbered('First', 12))],
		['two.xhtml', spoken('Untold', numbered('Quiet', 2))],
		['three.xhtml', spoken('Told again', numbered('Last', 2))],
		[
			'one.smil',
			overlay(
				'one.xhtml',
				'one.mp3',
				Array.from({ length: 12 }, (_, i) => [i * 5, i * 5 + 4])
			)
		],
		[
			'three.smil',
			overlay('three.xhtml', 'three.mp3', [
				[0, 3],
				[3, null]
			])
		],
		['one.mp3', tone(60)],
		['three.mp3', tone(6)]
	])
);

// A stand-in for an OpenID Connect provider with one person at it, who only has to agree.
const signing = generateKeyPairSync('ec', { namedCurve: 'P-256' });
const jwk = {
	...signing.publicKey.export({ format: 'jwk' }),
	kid: 'one',
	alg: 'ES256',
	use: 'sig'
};
/** @type {Map<string, URLSearchParams>} */
const grants = new Map();
const encoded = (/** @type {object} */ value) =>
	Buffer.from(JSON.stringify(value)).toString('base64url');

/** @param {import('node:http').IncomingMessage} request @param {import('node:http').ServerResponse} response */
async function identity(request, response) {
	const issuer = `http://${request.headers.host}/idp`;
	const url = new URL(request.url ?? '/', issuer);
	const json = (/** @type {number} */ status, /** @type {object} */ body) =>
		response.writeHead(status, { 'content-type': 'application/json' }).end(JSON.stringify(body));
	if (url.pathname === '/idp/.well-known/openid-configuration') {
		return json(200, {
			issuer,
			authorization_endpoint: `${issuer}/authorize`,
			token_endpoint: `${issuer}/token`,
			jwks_uri: `${issuer}/keys`,
			response_types_supported: ['code'],
			subject_types_supported: ['public'],
			id_token_signing_alg_values_supported: ['ES256']
		});
	}
	if (url.pathname === '/idp/keys') return json(200, { keys: [jwk] });
	if (url.pathname === '/idp/authorize') {
		const code = randomUUID();
		grants.set(code, url.searchParams);
		const back = new URL(url.searchParams.get('redirect_uri') ?? '');
		back.searchParams.set('code', code);
		back.searchParams.set('state', url.searchParams.get('state') ?? '');
		return response
			.writeHead(200, { 'content-type': 'text/html' })
			.end(`<!doctype html><title>Provider</title><a href="${back.href}">Agree</a>`);
	}
	if (url.pathname === '/idp/token') {
		let body = '';
		for await (const chunk of request) body += chunk;
		const sent = new URLSearchParams(body);
		const code = sent.get('code') ?? '';
		const asked = grants.get(code);
		grants.delete(code);
		const challenge = createHash('sha256')
			.update(sent.get('code_verifier') ?? '')
			.digest('base64url');
		if (!asked || asked.get('code_challenge') !== challenge) {
			return json(400, { error: 'invalid_grant' });
		}
		const now = Math.floor(Date.now() / 1000);
		const claims = {
			iss: issuer,
			aud: asked.get('client_id'),
			sub: 'grace-1',
			nonce: asked.get('nonce'),
			iat: now,
			exp: now + 300,
			preferred_username: 'grace',
			email: 'grace@example.com',
			email_verified: true
		};
		const signed = `${encoded({ alg: 'ES256', kid: 'one' })}.${encoded(claims)}`;
		const signature = sign('sha256', Buffer.from(signed), {
			key: signing.privateKey,
			dsaEncoding: 'ieee-p1363'
		}).toString('base64url');
		return json(200, {
			access_token: 'opaque',
			token_type: 'Bearer',
			id_token: `${signed}.${signature}`
		});
	}
	return json(404, {});
}

// A stand-in for a WebDAV server with one folder and one book in it.
const shared = Buffer.from('%PDF-1.4 The Invisible Man');
const signedIn = `Basic ${Buffer.from('reader:dav secret').toString('base64')}`;

/** @param {import('node:http').IncomingMessage} request @param {import('node:http').ServerResponse} response */
function dav(request, response) {
	if (request.headers.authorization !== signedIn) return response.writeHead(401).end();
	const path = new URL(request.url ?? '/', 'http://stand.in').pathname;
	const entry = (/** @type {string} */ href, /** @type {string} */ properties) =>
		`<d:response><d:href>${href}</d:href><d:propstat><d:prop>${properties}</d:prop>` +
		'<d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>';
	const folder = entry('/dav/', '<d:resourcetype><d:collection/></d:resourcetype>');
	const book = entry(
		'/dav/The%20Invisible%20Man.pdf',
		`<d:resourcetype/><d:getcontentlength>${shared.length}</d:getcontentlength>`
	);
	if (request.method === 'PROPFIND' && (path === '/dav/' || path.endsWith('.pdf'))) {
		const found = path === '/dav/' ? [folder] : [book];
		if (path === '/dav/' && request.headers.depth === '1') found.push(book);
		response.writeHead(207, { 'content-type': 'application/xml' });
		return response.end(`<d:multistatus xmlns:d="DAV:">${found.join('')}</d:multistatus>`);
	}
	if (request.method !== 'GET' || !path.endsWith('.pdf')) return response.writeHead(404).end();
	const [, start, last] = /^bytes=(\d+)-(\d+)$/.exec(request.headers.range ?? '') ?? [];
	if (start === undefined) return response.writeHead(200).end(shared);
	const end = Math.min(Number(last) + 1, shared.length);
	response.writeHead(206, { 'content-range': `bytes ${start}-${end - 1}/${shared.length}` });
	response.end(shared.subarray(Number(start), end));
}
// A stand-in for the mirror that free books come from, with a catalogue of two.
const catalog = `Text#,Type,Issued,Title,Language,Authors
1342,Text,1998-06-01,Pride and Prejudice,en,"Austen, Jane, 1775-1817"
98,Text,1994-01-01,A Tale of Two Cities,en,"Dickens, Charles, 1812-1870"
`;
const freeBook = zip([
	[
		'META-INF/container.xml',
		'<container><rootfiles><rootfile full-path="b.opf"/></rootfiles></container>'
	],
	[
		'b.opf',
		`<package><metadata><dc:title>Pride and Prejudice</dc:title>
		<dc:creator>Jane Austen</dc:creator></metadata><manifest/></package>`
	]
]);
// Where added books go: outside the library's own folder, until it is chosen for it.
mkdirSync(join(root, 'added'), { recursive: true });

// A stand-in for Open Library, so that looking up details never leaves this computer.
const found = picture('navy', '600x900');
const standIn = createServer((request, response) => {
	const path = new URL(request.url ?? '/', 'http://stand.in').pathname;
	if (path.startsWith('/idp/')) return identity(request, response);
	if (path.startsWith('/dav/')) return dav(request, response);
	if (path === '/cache/epub/feeds/pg_catalog.csv') return response.end(catalog);
	if (path === '/cache/epub/1342/pg1342-images-3.epub') return response.end(freeBook);
	if (path.startsWith('/cache/')) return response.writeHead(404).end();
	// The German National Library's search, as SRU answers it.
	if (path === '/dnb') {
		response.writeHead(200, { 'content-type': 'text/xml' });
		return response.end(
			`<searchRetrieveResponse xmlns="http://www.loc.gov/zing/srw/"><version>1.1</version>
			<numberOfRecords>1</numberOfRecords><records><record><recordData>
			<record xmlns="http://www.loc.gov/MARC21/slim"><leader>00000nam a2200000 c 4500</leader>
			<controlfield tag="001">1</controlfield>
			<datafield tag="100" ind1="1" ind2=" "><subfield code="a">Stoker, Bram</subfield></datafield>
			<datafield tag="245" ind1="1" ind2="0"><subfield code="a">Dracula</subfield></datafield>
			<datafield tag="653" ind1=" " ind2=" "><subfield code="a">(Zielgruppe)ab 16 Jahre</subfield></datafield>
			</record></recordData></record></records></searchRetrieveResponse>`
		);
	}
	if (path.startsWith('/b/id/')) {
		response.writeHead(200, { 'content-type': 'image/png' });
		return response.end(found);
	}
	const answer =
		path === '/search.json'
			? {
					docs: [
						{
							key: '/works/OL1W',
							title: 'Dracula',
							subtitle: 'A Mystery Story',
							author_name: ['Bram Stoker'],
							first_publish_year: 1897,
							subject: ['Horror'],
							cover_i: 42
						}
					]
				}
			: { description: 'A solicitor travels to meet a count.' };
	response.writeHead(200, { 'content-type': 'application/json' });
	response.end(JSON.stringify(answer));
});
await new Promise((ready) => standIn.listen(0, '127.0.0.1', () => ready(undefined)));
standIn.unref();
const { port } = /** @type {import('node:net').AddressInfo} */ (standIn.address());
writeFileSync(join(import.meta.dirname, '.issuer'), `http://127.0.0.1:${port}/idp`);

const binary = resolve(import.meta.dirname, '../../target/debug/shelfphonic');
const server = spawn(binary, [], {
	stdio: 'inherit',
	env: {
		...process.env,
		SHELFPHONIC_DATA_DIR: join(root, 'data'),
		SHELFPHONIC_LISTEN: `127.0.0.1:${listen}`,
		// Passkeys need a name, not a number. Some tests open the app at this one.
		SHELFPHONIC_PUBLIC_URL: `http://localhost:${listen}`,
		// The hosting tests manage the server with this.
		SHELFPHONIC_MANAGEMENT_TOKEN: 'e2e-management-token-0123456789abcdef',
		SHELFPHONIC_OIDC_ALLOW: '127.0.0.1',
		SHELFPHONIC_OPENLIBRARY_URL: `http://127.0.0.1:${port}`,
		SHELFPHONIC_OPENLIBRARY_COVERS_URL: `http://127.0.0.1:${port}`,
		SHELFPHONIC_DNB_URL: `http://127.0.0.1:${port}/dnb`,
		SHELFPHONIC_LOC_URL: `http://127.0.0.1:${port}/loc`,
		SHELFPHONIC_OUTBOUND_ALLOW: '127.0.0.1',
		// The email tests run a mail server on this machine.
		SHELFPHONIC_SMTP_ALLOW: '127.0.0.1',
		// The plugin test runs the example plugin on this machine.
		SHELFPHONIC_PLUGIN_ALLOW: '127.0.0.1',
		// The webhook test receives on this machine.
		SHELFPHONIC_WEBHOOK_ALLOW: '127.0.0.1',
		SHELFPHONIC_GUTENBERG_MIRROR_URL: `http://127.0.0.1:${port}`,
		SHELFPHONIC_STANDARD_EBOOKS_URL: `http://127.0.0.1:${port}`,
		SHELFPHONIC_LIBRIVOX_URL: `http://127.0.0.1:${port}`,
		// The podcast test serves its feed from this machine.
		SHELFPHONIC_PODCAST_ALLOW: '127.0.0.1'
	}
});
const stop = () => server.kill();
process.on('SIGTERM', stop);
process.on('SIGINT', stop);
server.on('exit', (code) => {
	rmSync(root, { recursive: true, force: true });
	process.exit(code ?? 0);
});
